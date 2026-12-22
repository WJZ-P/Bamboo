# Director 线程设计（S4 改法 D）

> 状态：**设计稿，等用户拍板**（2026-11-28，分支 `cl-director`）。没有改任何代码。
> 前置实测：[`performance-optimizations.md` 第 32 节（S0）](performance-optimizations.md#32-s0-世界线程实测区分做事空队列与-50-ms-派活节奏2026-11-27)；
> 改法 A 的原型和数字在分支 `cx-s4` 的第 34 节（没有合入 main）。
> 记号：`[事实]` 是实测或读代码得到的，`[推导]` 是由事实算出来、还没有实测的。

## 0. 结论

1. **目标**：区块流水线的推进（收回执、派下一阶段、完工组装、读盘结果的续跑）完全离开世界线程，
   由回执事件驱动，不再等 50 ms 的刻边界，也不再占刻内时间。世界线程每刻只做三件和区块平面
   有关的事：把票 / 玩家位置的变化交给 Director、在刻边界从信箱收完工的区块束、推进存盘记账。
2. **终点是 actor**：Director（票表、区块记录、生成依赖图、执行器）成为独立线程上的 actor，
   世界线程和它只靠有序消息来往。这正是 `world-model-design.md` 第 2 节「主控是几个 actor，
   先放在一条线程上，以后要拆不用改设计」预留的拆法。
3. **分四段走**（第 7 节）：D1 完工组装进计算池 → D2 Director 线程（**共享宿主 + 有序外发簿**，
   分支上缺省关，2026-11-29 集成后服务端缺省 `director_mode = thread`，见第 10 节）→ D3 去掉依赖波次里多余的互斥 → D4 把共享宿主换成消息（actor）。D2 已经拿到
   吞吐和「不拖刻」两项收益的绝大部分，D4 再拿走世界线程上剩下的票传播和回执记账。
4. **预期** `[推导]`：空载吞吐与改法 A 持平（Paced 8 / 12 线程 2.3–2.6×）；35 ms 刻负载下
   A 掉到 1.6–1.8×，D 不依赖世界线程的空闲窗口，预期保持在接近空载的水平，即比 A 再高
   约 1.3–1.6×；开刻晚到 p95 从 A 的 12–16 ms 回到基线量级（约 0.5 ms + 一次锁交接）。
   这些数字要用第 7 节 D0 的真实负载基准验证，不是承诺。
5. **内容不变**：种子地图、结构、生成期刷怪、存档字节、协议都不变；区块内容与线程数、回执
   到达时刻无关（第 5 节）。会变的只有「区块哪一刻交付」，这在计算池模式下本来就不确定。
6. 需要用户定的点在第 9 节。

## 1. 现状和三种已试 / 已评的改法

`[事实]` 现在 Director 和它的宿主（`crates/mc-bamboo-game/src/director_host.rs` 的
`DirectorHost`）在世界线程上。一刻里它被调用三次：

| 调用 | 位置 | 做什么 |
|---|---|---|
| `poll_io` | `World::inbound_phase` 开头 | 收 IO 回执和计算池回执（`collect_compute`，按 `TaskId` 排序），一次 `pump` |
| `tickets` | `World::apply_ticket_ops`（收包、`sync_player_tickets`） | 票的增减 → 等级传播 → 派读盘 / 生成 / 收回 |
| `tick` | `Master::director_step` | `Event::Tick`：超时票、收回延迟、匀速存盘 |

`pump` 把 `Effect::Submit` 交给执行器 `run_task`：`Generate` / `Decode` / `Save` 进计算池，
`Assemble` 在世界线程内联（克隆快照、合地物写、`build_region_column`、`set_generated_light`、
`spawn_original_mobs`）。池回执只在下一刻的 `poll_io` 才被收走，所以**一个依赖波次至少跨一个
刻边界**。

`[事实]` S0（第 32 节）：8 / 12 线程 Paced 下池子空队列等活 58.50% / 68.61%，世界线程每块
真实做事 9.8–10.1 ms（其中组装 5.0–5.2 ms），等 25–44 ms。瓶颈是派活节奏。

| 改法 | 做法 | 结果 / 问题 |
|---|---|---|
| A（`cx-s4` 原型） | 世界线程在两刻之间的空闲窗口里反复收回执、`pump` | 空载 Paced 2.32–2.57×；35 ms 合成刻负载下只有 1.62–1.79×，开刻晚到 p95 12–16 ms，超期刻从 4.0% / 4.2% 升到 7.0% / 11.9%。原因：续派和组装仍占世界线程，刻越忙窗口越小，批次不可抢占 |
| B | 按依赖波次而不是按刻推进整刻 | 牵动 20 TPS 的相位，否决 |
| C | 预派下一阶段 | 不解决「回执没人收」；改成事件驱动之后预派能省的只剩一次唤醒往返（第 8 节） |
| **D（本稿）** | 流水线推进换到独立线程，事件驱动 | 见下 |

官方 26.3 的对应结构 `[事实，读反编译源码]`：`ChunkMap.runGenerationTask` 把
`ChunkGenerationTask.runUntilWait()` 交给 `worldgenTaskDispatcher`（`ChunkTaskDispatcher`），
返回的 future 完成后 `thenRun` 再调一次 `runGenerationTask`——**阶段的接续由 future 完成触发，
和 tick 无关**；需要主线程的部分经 `ServerChunkCache.pollTask`，`MinecraftServer.pollTaskInternal`
在 `waitUntilNextTick` 的等待里也会服务它。D 和官方一样让接续不等刻，但不照搬官方执行器：
Bamboo 的阶段是纯函数加不可变快照，交付仍然只在刻边界。

## 2. 终点结构（D4，actor）

```text
世界线程（主控：Global + 岛的调度）                Director 线程
┌──────────────────────────────┐   有序消息 →    ┌───────────────────────────────┐
│ 区块口（ChunkPort）             │  Tickets/Tick   │ Director 状态机（票表、记录、依赖图）│
│  邮筒 posts、分区器、拆合队列      │  Delivered/     │ 执行器：待办堆、生成期表、停放表     │
│  island_chunks、已加载区块的判脏   │  Returned/Lost  │ 卸载存盘、写盘队列、IO 回执         │
│                              │  Snapshots…    │                               │
│  刻边界：按序重放外发簿            │ ← 有序外发簿     │ 事件：世界消息、池回执、IO 回执      │
└──────────────────────────────┘  Mail/Owner/    └──────┬──────────────▲─────────┘
                                   Levels/SaveAck        │ 任务          │ 回执（唤醒）
                                                  计算池（生成各阶段、组装、解析、序列化）+ IO 线程
```

### 2.1 归属

| 数据 | 现在 | D2（共享宿主） | D4（actor） |
|---|---|---|---|
| `Director`（票表、`ChunkRecord`、在途 / 待派任务） | 世界线程 | 宿主锁内；两条线程都能推进 | Director 线程独占 |
| 生成期表：`partials`、`feature_deltas`、`generated_light`、`generated_structures`、`disk_upper_bytes`、`disk_saved_after_features`、`resumed_after_spawn` | 世界线程 | 宿主锁内 | Director 线程独占 |
| 计算池句柄、待办堆 `compute_backlog`、`cancelled_compute`、`early_replies` | 世界线程 | 宿主锁内 | Director 线程独占 |
| 停放表 `parking`、卸载存盘（`Task::Save`、`save_queue`、`pending_writes`）、IO 回执 | 世界线程 | 宿主锁内 | Director 线程独占 |
| 邮筒 `posts`、分区器 `islands` / `island_deltas` / `topology` / `held_islands`、`island_chunks` | 世界线程 | **只有世界线程碰**（Director 线程的产出进外发簿） | 世界线程独占（区块口） |
| 已加载区块的判脏（`saved_revisions`、`loaded_save_tick`、`dirty_pending`、`retry_dirty`） | 世界线程 | 宿主锁内，只有世界线程的调用读写 | 世界线程独占；`Written` / `WriteFailed` 经外发簿转来 |
| 区块束本体（`Box<RegionColumn>`） | 流水线里归宿主，交付后归岛 | 不变 | 不变 |
| 岛、`Region`、玩家、`Global` | 世界线程 / tick 线程 | 不变，Director 线程**永远拿不到** | 不变 |

硬规则不变：世界状态只有一个所有者；Director 线程不读不写任何 `Region`；它不做 IO（磁盘仍在
IO 线程）；计算池只跑纯函数。

### 2.2 消息协议（D4；D2 里同样的内容以「加锁调用 + 外发簿」的形式出现）

世界线程 → Director（一条 FIFO，带序号）：

| 消息 | 来源 | 说明 |
|---|---|---|
| `Tickets { ops }` | `apply_ticket_ops` | 玩家移动、视距、强加载、传送门 / 珍珠票 |
| `Demand(snapshot)` | `publish_player_demand` | 优先级用的玩家位置和方向 |
| `Tick { now_tick }` | `director_step` | 超时票、收回延迟、匀速存盘的节拍。**Director 自己没有时钟** |
| `Delivered` / `Returned` / `Lost` | 岛的 `MailReport`、判死 | 归属回执，原样是现在的 `Event` |
| `Reassign { pos, region }` | 拆合 | 对应 `Director::reassign_region` |
| `Snapshots { encoded, now_tick }`、`SaveAll`、`FlushBarrier`、`PlayerWrite`、`FileWrites` | 存盘路径 | 所有写盘请求经 Director 线程进同一条写盘队列，`(pos, seq)` 的先后由这条 FIFO 保证 |
| `Rules { spawn_mobs, saves_enabled }` | 游戏规则 / `save-off` | 现在的 `set_spawn_mobs`、`set_saves_enabled` |
| `Sync { seq }` | 见 3.2 | 栅栏：请 Director 处理到这个序号后回一声 |
| `Shutdown` | 关服 | 见第 6 节 |

Director → 世界线程（**外发簿**，一条有序记录流，世界线程在固定点按序重放）：

| 记录 | 重放时做什么（都是今天 `pump` 里已有的代码） |
|---|---|
| `Mail(RegionMessage)`：`Deliver` / `Reclaim` / `LevelChanged` | `region_message` / `route_message`：按分区器选岛，投进 `posts` |
| `Owner { pos, owner }`、`Levels(Vec<ClassifiedLevelChange>)` | `note_owner` / `note_level_changes`：喂分区器 |
| `Forgot { positions }` | 清世界侧的每区块存盘记账 |
| `SaveAck`：`Written` / `WriteFailed` / `Flushed` / `PlayerWritten` | 判脏表、`/save-all` 回执、玩家存档副本 |
| `Synced { seq }`、`Failed { reason }` | 栅栏回声；致命错误 |

序号规则：世界消息带单调序号；外发簿的每条记录带「产生它时已处理到的世界序号」。这只用于栅栏
和排错，不参与任何内容决定。存盘序号 `SaveSeq` 现在由 `Director::allocate_save_seq` 分配，
D4 改成两边共用一个原子计数器：同一个区块任一时刻要么在岛上（世界侧拍快照），要么已经收回
（Director 侧卸载存盘），两者之间隔着 FIFO 里的 `Returned` / `Deliver`，所以序号大小仍然
等于因果先后。

## 3. 一刻里的相位，和官方的对应

### 3.1 什么变、什么不变

| 事 | 官方 26.3 | Bamboo 现在 | D |
|---|---|---|---|
| 票和等级传播 | 主线程：`ServerChunkCache.tick` 里 `TicketStorage.purgeStaleTickets`、`runDistanceManagerUpdates`；`pollTask` 里也跑 | 世界线程同步，`Event::Tickets` / `Event::Tick` | **相位不变**：D2 仍在世界线程同步做；D4 由栅栏保证世界线程在原来的位置拿到结果（3.2） |
| 已加载区块换 tick 档（谁 tick） | 同上，同步 | `LevelChanged` 信：齐步当刻生效，分离 / 混合驱动下一刻开头生效 | **不变**。这条影响红石和刷怪时序，不允许多晚一刻 |
| 生成阶段的接续 | future 完成即续，`ChunkTaskDispatcher` 工作线程 | 等下一刻 `poll_io` | **回执即续**，和官方同类 |
| 完工组装、生成期刷怪 | 工作线程（`ChunkStatus.SPAWN` 是生成任务的一步） | 世界线程内联 | 计算池（D1） |
| 区块进入世界（可 tick、可发送） | 主线程任务，刻内或 `waitUntilNextTick` 期间 | 岛在自己一刻开头收信，有每刻预算 | **不变**：仍只在刻边界经信箱进岛 |
| 发给玩家 | `PlayerChunkSender.sendNextChunks`，每刻 | `PlayerChunkSender` 的移植，每刻 | 不变 |
| 运行中存盘 | `ChunkMap.saveChunksEagerly` 每刻 ≤ 20、`autoSave` 6000 刻一次存完 | 由 `Event::Tick` 推：每刻 20 个，积压多时按 6000 刻存完一圈加量，不在一刻里全存 | 节拍仍是世界线程发来的 `Tick` |
| 卸载 | `ChunkMap.processUnloads`，看 `haveTime`，本来就不确定 | 收回延迟到期 → `Reclaim` → 岛在刻边界交回 → 序列化 → 写盘 | 决定收回的时刻不变（由 `Tick` 推）；交回之后的序列化 / 写盘不再等刻 |
| 读盘 | `ChunkMap.scheduleChunkLoad`，异步 | IO 回执下一刻开头收，解析完再等一刻 | IO 回执即解析、即续跑；已存区块的加载少等 1–2 个刻边界 |

### 3.2 「票的变化晚一刻」怎么处理

风险：如果 Director 完全异步，第 N 刻收包阶段发出的票变化，其 `LevelChanged`（已加载区块
进出 tick 范围）可能赶不上岛第 N+1 刻开头收信，变成不确定的「有时多晚一刻」。官方的等级传播是
主线程同步的；这一条属于必须精确的层级（红石时序、刷怪）。

做法：

- **D2**：票仍由世界线程自己推进（加锁调用今天的 `DirectorHost::tickets`），当场得到
  `LevelChanged` / `Reclaim` 并投信。相位和今天逐条相同，没有新的延迟。
- **D4**：世界线程在今天调用 `tickets` / `tick` 的位置发消息，在今天「需要结果」的位置（齐步：
  当场；分离 / 混合：这一刻派岛之前）发 `Sync` 并等回声。等待的上限是 Director 处理这批票的
  时间（等级传播实测 126–141 µs / 次跨区块），而这段时间今天本来就花在世界线程上；发消息和
  等回声之间世界线程可以继续处理别的入站包，所以净效果是等得更少。Director 线程在两个事件之间
  先看世界消息，栅栏最多被一条池回执的处理挡住（D1 之后没有组装，是几十微秒级）。

只由异步完成决定的事（`Deliver` 哪一刻到）不受栅栏约束，这部分本来就不确定。

### 3.3 外发簿在哪重放（D2 / D4 相同）

世界线程每次进入宿主（`poll_io`、`tickets`、`tick`、`accept_replies`、拆合、存盘）时**先把外发簿
按序重放完，再做自己的事**。所以世界线程看到的是：「上次调用之后到达的回执，全部在这次调用
开头被处理了」——这和今天「回执在 `poll_io` 里一次收齐」是同一种执行，只是 Director 内部状态
推进得更早。世界侧的代码（分区器、拆合队列、信箱预算、混合驱动的落地顺序）看不到任何新的
交错，原有不变量和测试不用重新论证。

- 齐步（`island_threads = 0`）：重放之后照旧 `flush_mail`，岛当场收信。
- 分离 / 混合：重放只投进 `posts`，岛在自己一刻开头 `take_posted`，和今天相同。
- 精确对照模式（齐步 + `chunk_worker_threads = 0` 内联执行器）不起 Director 线程，逐字节等于 main。

## 4. D2：共享宿主怎么做（第一段可测的线程化）

D2 不拆 `DirectorHost` 的字段，只加一条线程和三样东西：

1. **宿主放进互斥量**。世界线程原有的每个调用点改成「取锁 → 重放外发簿 → 原调用」。开关关着时
   不起线程、不建外发簿，走原路径。
2. **Director 线程的循环**：`park` 等唤醒（计算池工作线程寄出回执后、IO 线程回执后各
   `unpark` 一次；`park` 的令牌语义保证不丢唤醒）→ 取锁 → 收 IO 回执和池回执（池回执按
   `TaskId` 排序）→ `pump`，其中面向岛 / 分区器的产出（`Effect::ToRegion`、归属和等级变化）
   **不执行，按序记进外发簿**；面向执行器的（`Submit`、`Cancel`、`Park`、`DropSnapshot`）当场
   执行，于是下一阶段立即进池 → 放锁。
3. **世界线程优先**：世界线程要锁时先置 `world_waiting`；Director 线程每处理一小批回执（上限
   例如 8 条）就看一眼，置位则立即放锁让路。世界线程等锁的上限是一小批回执的 `pump`
   （D1 之后不含组装）。这个等待要由 D0 的基准量出 p95 / p99，目标 < 1 ms。

为什么先做 D2 而不是直接 D4：D2 的世界侧接口（取锁的句柄 + 外发簿）就是 D4 的消息接口的
雏形，D4 只是把「加锁调用」逐个换成「发消息」，把字段按 2.1 的表分到两边。D2 用约十分之一的
改动量先把收益量出来，也先把确定性证据（第 5 节）拿到。

D2 相比 D4 少拿的部分 `[推导]`：世界线程仍自己做票的等级传播、岛回执的 `pump` 和存盘记账。
按实测 126–141 µs / 次跨区块：20 名飞行玩家约 2 次 / 刻 ≈ 0.3 ms / 刻；200 名移动玩家约
20 次 / 刻 ≈ 2.8 ms / 刻。D4 把这部分并到 Director 线程上和收包并行。

## 5. 确定性：为什么内容与线程数、到达时刻无关

要证的命题：对任意两次执行（线程数不同、回执到达顺序不同、Director 在线程上或不在），每个
交付的区块束的方块、光照、方块实体、生成期实体、`structures` 标签逐字节相同。

既有事实（`world-model-design.md` 5.3.1，测试 `inline_and_pool_produce_identical_worlds`，
S0 / `cx-s4` 的 16 组逐字节对照）：

1. **阶段是纯函数**：输出只由（生成配置、坐标、阶段、中心快照、邻居快照）决定；快照是不可变
   `Arc<GeneratedChunk>`，发出后不改写。
2. **缺邻居不改结果**：邻居快照拿不到时计算线程用纯函数现算；`features` 的中心还会重算 8 个
   邻居中心溢进来的写，所以「邻居任务有没有先落地」不影响集合。
3. **合并顺序固定**：`feature_deltas` 的追加顺序随 `TaskId` 变，但完工组装按来源中心的固定
   先后合（`merge_feature_writes`），与追加顺序无关。
4. **组装的输入完备由状态机保证**：`Task::Assemble` 只在依赖阶段全部到齐后派出，这是 Director
   的状态条件，不是时间条件。
5. **生成期刷怪按坐标定种**：`worldgen_mobs::spawn_original_mobs` 用 `WorldgenRandom` 的
   decoration seed，不碰世界随机源。
6. **Director 没有墙钟**：它的输入只有事件；`TaskId` 的分配顺序随到达顺序变，但 1–5 里没有
   任何一项读 `TaskId` 的数值。

D 新增的只有三处，各自的论证：

- **谁在推进状态机**：D2 靠锁、D4 靠独占，任一时刻只有一条线程在 `pump`，事件仍是串行处理；
  状态机看到的是某一个合法的事件全序，上面 1–6 对任何全序都成立。
- **组装进池（D1）**：派发时把这个位置在 5 张表里的输入**一次全部移出**交给任务，任务期间
  世界 / Director 侧不再持有；取消沿用 `cancelled_compute`（回执丢弃，重派时纯函数给出同样
  结果）；`Forgot` 清表时输入已经不在表里，不会清掉任务手里的数据。
- **`SPAWN_MOBS` 规则的读取时刻**：从「组装那一刻」提前到「派发那一刻」。只在规则切换的瞬间
  可见，和今天「落在哪一刻」的不确定是同一类，不影响概率。

验收证据（每段都要有）：

- `director_pipeline_bench --full-only --dump-blocks/--dump-light/--dump-entities`：
  {关, 开} × {1, 4, 8, 12 线程} × {reply, paced} 全部与关开关的基线 `cmp` 相同，并对上
  第 32 节归档的 SHA256。
- **乱序压力**：给池任务注入随机延迟（现有 `BAMBOO_FAKE_GEN_DELAY_US` 的思路，按 `TaskId`
  哈希取不同延迟）打乱到达顺序，多个延迟种子的导出仍逐字节相同。
- 带存档的往返：生成 → 改方块 → 卸载存盘 → 重新加载 → 关服，盘上字节与内联执行器相同
  （扩展 `inline_and_pool_produce_identical_worlds` 加一档「Director 线程」）。
- 官方小样本回归：`gen-world --seeds 1 --chunks 1`、`structure-e2e` 定点、`natural-spawn`。

## 6. 失败、关服、生命周期、背压

**启动**：`World::build` 在计算池和 IO 线程建好之后起 Director 线程；起不来按现有计算池
起不来的规则拒绝启动。

**关服**：世界线程先置停止标志并 `join` Director 线程（它处理完手里这一小批就退出），之后
宿主重新只归世界线程，**原样走现有的 `DirectorHost::shutdown`**（`Event::Shutdown` → 阻塞
`drain_compute` → 收回、写盘、`flush`）。关服路径没有并发，不需要新的排空逻辑。混合驱动
关服时没回来的岛、判死（`lose_chunks`）都是世界线程的调用，规则不变。

**Director 线程 panic**：线程体包 `catch_unwind`，置 `failed`；世界线程下一刻开头发现后按
R12 走致命关服（和 `compute_failed` / `io_failed` 同一处）。互斥量中毒按「拿数据继续」处理，
因为接下来只做关服保存。计算池任务 panic 仍是 `BadChunk` / `SaveFailed`，不到这里。

**世界线程卡住或很慢**：Director 线程继续把在途的波次跑完，产出积在外发簿；受下面的背压
约束，不会无界增长。

**背压和内存**：去掉刻节奏之后，流水线可以比岛收信更快。约束有三层，前两层是现有的：

1. 池内任务上限 `线程数 × POOL_JOBS_PER_THREAD(4)`，其余留在待办堆；每名玩家的在途配额
   （`demand_in_flight`）。
2. 写盘背压（`MAX_PENDING_WRITES`、`MAX_PARKED_BOXES`）。
3. **新增：未收走的完工区块束上限**。记「已组装、还没被岛收下」的区块束数（外发簿里的
   `Deliver` + 邮筒 + 岛信箱里因预算留下的）。超过上限（初值取 `max(2 × 每刻交付预算,
   线程数 × 8)`，由基准校）时 Director 不再派新的 `Assemble`，上游的 `partials` 随之被每玩家
   配额挡住。岛每收一批就放行。

内存 `[推导]`：每个在途区块的 CARVERS 快照约 393 KiB、完工区块束在邮筒里各算一份。流水线
变快后单个快照的存活时间变短，在途数由 1、3 两层限住，峰值不应高于今天；D0 的基准同时记
峰值 RSS 来验证。

**取消**：票撤了 → `Effect::Cancel`：待办里的当场删；池队列里的出队时不跑；在跑的跑完丢弃。
事件驱动之后「已经在跑」的比例会升高（任务不再在待办里等一刻），多出的作废计算由基准的
「取消任务数 / 池 CPU」一栏量出来。

## 7. 分段计划

| 段 | 内容 | 主要文件 | 完成标准 | 开关 |
|---|---|---|---|---|
| **D0 真实负载基准** | `mc-bamboo-loadtest` 加「刻负载 + 持续生成」场景：红石机器网格（现有 `scenario.rs` 九台机器）+ 生物 + 飞行假玩家，真实 `Server::run` 节拍；A 接进 `World::run` 的空闲窗口（实验开关）以便公平对比；输出区块吞吐、到达延迟、刻 p50/p95/p99、开刻晚到、超期刻数、池空等、峰值 RSS | `tools/mc-bamboo-loadtest/*`、`bench.rs`、`world.rs` 的 `run`（很小） | 关 / A 两档在 3 个负载档上各 3 轮交替的表；开关全关时与 main 行为相同 | `--director-mode tick\|subtick`，缺省 `tick` |
| **D1 组装进池** | `ChunkWork::Assemble`：`build_region_column` → `adopt_upper_content` → `set_generated_light` → `spawn_original_mobs` → `set_structures_tag` → 抬 `Full`；宿主只做移出输入、派发、收回执（`starlight-parallel-light.md` 5.2 的方案 B） | `chunk_jobs.rs`、`director_host.rs` 的 `run_task` / `compute_event` | 第 5 节的逐字节对照；取消 / `Forgot` / 读盘续跑三条路径的测试 | `assemble_in_pool`，缺省关（刻节奏下多一次往返会多等一刻，单独打开没有收益） |
| **D2 Director 线程** | 第 4 节：宿主进互斥量、外发簿、Director 线程循环、唤醒钩子、世界线程优先、未收走区块束上限 | `director_host.rs`（新模块 `director_thread.rs`）、`compute_pool.rs`（唤醒钩子）、`mc-bamboo-storage` 的 `chunk_io.rs`（唤醒钩子）、`world.rs` 的调用点 | 第 5 节全部证据；D0 基准上 {tick, subtick, thread} 三档对比；世界线程等锁 p99；线程 + 生命周期代码过代理评审 | `director_mode = thread`，缺省仍是 `tick` |
| **D3 依赖波次** | 见第 8 节：先量被什么挡住，再按数据去掉 `features` 的写范围互斥 | `mc-bamboo-world` 的 `director/pyramid.rs`、`state.rs` | 逐字节对照；Reply / thread 档池空等下降 | 独立开关，缺省关 |
| **D4 actor** | 按 2.1 / 2.2 把共享宿主拆成 Director 线程独占 + 世界侧区块口，锁换成消息和栅栏 | `director_host.rs` 拆成两半 | 同 D2；世界线程上宿主耗时降到只剩重放和收信 | 并入 `director_mode = thread` |

D0 和 D1 互不碰同一个文件，可以同时做；D2 依赖 D1（否则锁里有每块约 5 ms 的组装，世界线程
等锁就是这么久）；D3 和 D2 互相独立；D4 在 D2 的数据出来之后做。

## 8. 预派（改法 C）和依赖波次

事件驱动之后，「回执到 → 下一阶段进池」之间只剩一次线程唤醒加一小段 `pump`（亚毫秒），而一个
阶段任务是 10 ms 量级；池队列里本来就压着 `线程数 × 4` 个任务当缓冲。所以预派能再省的上限是
唤醒往返占任务时长的比例，`[推导]` 低于 5%，却要引入作废计算和一套预派 / 过期记账。**本稿不做
预派**；如果 D2 之后基准显示唤醒往返是可见的一项，更便宜的做法是**池内接续**：同一区块的
下一阶段若只依赖自己刚算完的输出，就在同一个工作线程上接着跑，不经 Director。

真正还剩的空等在依赖波次上。`[事实]` Reply 模式（没有刻节奏）下 8 / 12 线程仍有
26.43% / 37.60% 的空队列等活，`cx-s4` 开着 A 时是 31% / 42%。读代码看到一个候选原因：
`director/pyramid.rs` 里 `features` 的 `write_radius` 仍是 1，`Director::drive` 用
`write_ranges_overlap` 不让切比雪夫距离 ≤ 2 的两个 `features` 任务同时在途，一次 `drive` 最多
跳过 `MAX_SKIPS_PER_DRIVE = 16` 个被挡的任务。可是 `features` 早已不写邻居：它产出纯数据增量，
邻居溢进来的写由中心纯函数重算（5.3.1）。**如果这条互斥已经没有要保护的东西**，9×9 的一批里
同时最多只能跑约 9 个 `features`，这正好会在 8–12 线程时表现为波次内空等。这是 `[推导]`，
没有实测：D3 先加计数（被写范围挡住 / 被每玩家配额挡住 / 被池上限挡住的任务数），确认之后在
开关后去掉，逐字节对照通过再谈缺省。

## 9. 需要用户定的点

1. **终点选 actor（D4）**。它是性能上限：世界线程上和区块平面有关的只剩重放外发簿和岛收信。
   代价是把约 3900 行的 `DirectorHost` 按归属拆成两半，存盘记账的消息化是其中最绕的一块，
   属于必须过代理评审的线程 + 生命周期代码。请确认按「D2 先落地量数字，再做 D4」的顺序走，
   还是要求跳过 D2 直接做 D4（收益相同，D2 的共享宿主代码会在 D4 被替换掉一部分；不经 D2
   则第一份可信数字要晚得多）。
2. **D4 的栅栏**（3.2）：世界线程在派岛之前等 Director 处理完本刻的票，上限是今天本来就在
   世界线程上花的等级传播时间。另一种选择是不等，换来世界线程完全不阻塞，但已加载区块换
   tick 档会不确定地多晚一刻，触到「红石时序 / 刷怪必须精确」的层级。本稿选**等**。
3. **新增一条线程**。缺省线程数从「世界线程 + tick 线程 + 计算池 + IO」多一条常驻的 Director
   线程（大部分时间在 `park`）。验收通过后是否把 `director_mode = thread` 设为计算池模式
   （`chunk_worker_threads ≥ 1`）的缺省；精确对照模式永远不起这条线程。
4. **是否做成 `bamboo.toml` 的用户项**，还是验收前只留环境变量 / 基准参数。
5. **`SPAWN_MOBS` 规则读取时刻提前到派发时**（D1，第 5 节）。只在切换规则的瞬间可见。
6. **A（`cx-s4`）的去留**。D0 需要把 A 接进 `World::run` 才能在真实负载下公平对比；对比完
   如果 D2 在各档都不差于 A，建议 A 的原型不合入 main，只保留它的基准和文档。
7. **D3 去掉 `features` 写范围互斥**：先量后改，改动在 `mc-bamboo-world` 的 Director 状态机里，
   改变「同时在途的任务集合」，不改内容。量出来确实是它再请用户确认。
8. **吞吐目标**。第 32.3 节的 +15%–30% 是按「只回收一半」定的；A 的空载数据已经是 2.3–2.6×。
   建议 D2 的验收目标定为：真实负载基准的三个负载档上吞吐都不低于 A，且 35 ms 档的超期刻
   比例不高于关开关的基线。

## 10. 现状

- 2026-11-28：设计稿；没有代码。D0、D1 的任务已派出（分支 `cb-d-loadbench`、`cb-d-assemble`）。
- 2026-11-28：D1 在 `cb-d-assemble` 落地为缺省关闭的 `WorldConfig::assemble_in_pool`：完工组装
  抽成纯函数 `chunk_assemble::assemble` 进计算池，世界线程一次取出 7 张表输入、下一刻收回执；
  逐字节对照与性能见 `docs/performance-optimizations.md` §35，纯 `paced` 吞吐下降故缺省关。
- 2026-11-28：D2 在 `cb-d-thread` 落地为缺省关闭的 `WorldConfig::director_thread`。本任务书把
  第 4 节的「宿主放进互斥量」细化成**独占交接**：`Box<DirectorHost>` 与占位宿主交换指针借出
  / 收回，没有互斥量包着宿主；新模块 `director_thread.rs` 放线程、交接槽和循环，
  `async_pump` 与外发簿加在 `director_host.rs`，`ComputePool` / `ChunkIo` 加可选唤醒句柄。
  借出窗口 W1（刻间 `wait_until` 前后）、W2（分离 / 混合驱动的等岛窗口，混合 `catch_up`
  不借）；先修了停放表续跑丢上层内容的路径（评审第 3 条）。逐字节 8 组 × 3 份全同、
  SHA256 与 §34.5 一致；性能、口径、疑点与「收回 p99 未达 < 1 ms 目标」见
  `docs/performance-optimizations.md` §36。仍缺省关、未合入生产节拍，待用户拍板。
- 2026-11-28（评审后续作）：修了 D0/D2 评审的两处必修——线程 panic 后再借出会在
  `Condvar` 上卡死（`lend` 查 `failed` / `join.is_finished()`，`recall` 直接取回 `Offered`）、
  多岛 + Director 线程窗口里 `Ready` / `Forgot` 只走单岛记账分支不跑 `flush_island_deltas`；
  补了多岛 + 混合驱动 + Director 线程开 / 关的收尾逐字节对照、乱序压力
  （`BAMBOO_POOL_DELAY_SEED` 按 `TaskId` 注入 0–3 ms，3 个种子全同）和背压上限触达测试。
  两轮「收回等待」并列见 §36.6（空闲轮 p99 224–256 µs 达标、重负载轮 4–5 ms 未达标）。
- 2026-11-28（复审后续作二）：修了 W2 借出窗口里判死跑在占位宿主上的问题——`bury`
  开头先 `recall_director()` 收回真宿主，附「借出窗口里判死」复现测试；占位检查从
  `debug_assert!` 改成正式构建也生效的 `assert!`，并扩到 `DirectorHost` 全部
  `pub(crate)` 入口（含只读与存盘相关方法）；`director_thread.rs` 模块文档新增
  「借出窗口里可达函数」逐项核对表（碰不碰 `master.host`、在哪一行之前收回）。
- 2026-11-28：D0 在 `cb-d-loadbench` 落地——`World::run` 用缺省关闭的 `director_mode` 接入改法 A，
  `genload-*` 真实刻负载 + 持续生成场景、`run-genload.sh` + Node 汇总与实测表见
  `docs/performance-optimizations.md` §37；`thread` 值尚未实现。
- 2026-11-28（集成，分支 `cb-d-integrate`）：D0、D1、D2 合到一起。用户决定第 1 点（先 D2 再 D4）
  和第 6 点（删掉改法 A 的原型）：`subtick` 取值、`s4_subtick_dispatch`、`World::run` 的续派
  窗口和基准的 `--s4` 都删了，开关统一成 `director_mode = tick | thread`（缺省 `tick`，
  与 main 逐字节相同；`thread` = D1 + D2，没有计算池时当作 `tick`）。集成时又补了三件事：
  宿主的 `profiler` 字段改成带占位检查的入口，并加了扫源码的测试守住每个 `pub(crate)` 入口；
  用真实的 `World::tick` 覆盖「借出窗口里判死」和「借出窗口里收到关服」；混合驱动下
  `chunks_delivered` 改按岛交回时的信箱计数算，收回等待记进打报告的剖析器。`thread` 在
  真实负载（`genload`，单岛分离 / 多岛混合两组）下的第一份数字和收回等待表见
  `docs/performance-optimizations.md` §38。
- 2026-11-28（用户对其余几点的决定，`prompts/user-decisions-1128.md` 第 4–7、9、10 条）：D4 派岛前
  不等 Director 处理完本刻的票；开计算池时缺省 `thread`；`bamboo.toml` 暴露 `director_mode`；
  `spawn_mobs` 在派发时读；验收目标是三档负载下吞吐不低于 A、35 ms 档超时刻不多于基线；
  `chunk_worker_threads` 缺省取逻辑核数一半夹在 2..=8。集成分支做了其中的配置项和线程数缺省；
  **「缺省 `thread`」没有做**：真实负载下 `thread` 把岛的一刻拖到 1–2 秒（自然刷怪按新交付的区块
  现算结构刷怪索引，§38.4），三档都是 100% 的刻超过 50 ms，不满足验收目标。先修这一处，
  再量一遍，再改缺省；D4 排在集成合并之后。D3 没开工。
- 2026-11-29（集成分支续）：合进 main 和 cb-crash。cb-crash 让自然刷怪从区块上存着的结构引用 /
  起点回答结构刷怪表（官方 `ChunkGenerator.getMobsAt` 的做法），不再在岛线程上从种子现算，
  §38.4 的 1–2 秒刻随之消失。重测（§39）：真实负载三档客户端收到的区块 `thread` 是 `tick` 的
  1.11× / 1.22× / 1.24×（A 在 §37.4 是 0.99× / 1.07× / 0.98×），35 ms 合成档超期刻中位 0%（`tick` 38.9%），
  达到第 9 节第 8 条的验收目标，**服务端缺省改成 `thread`**（`bamboo.toml`、桌面 APP 同步；没有计算池时
  按 `tick`），`tick` 留作排查。同时修了那条偶发的字节差异：读盘进来的区块再存时把读盘那份
  `Heightmaps` 原样写回，和走停放表回来的区块字节不同（`chunk_nbt::refresh_live_heightmaps`，附确定性回归测试）；
  以及判死前先重放外发簿，免得漏看 Director 线程窗口里发给死岛的信。D3、D4 没做。
- 2026-11-29（D3 合进来）：`features` 的写范围互斥去掉了（`performance-optimizations.md` §40），
  同时带上复查的两处修复：全新区块的 `light` 不再拿读盘恢复的半成品邻居快照（邻居一律现算），
  `features` 再跑一遍时地物写整份换掉而不是追加。`thread` 下 Director 线程走的是同一个
  `run_task` / `merge_generated`，组装派进池前 `take_assemble_inputs` 把这几张表一起清掉，所以
  两处修复在 `thread` 和 `tick` 下行为相同。D4 没做。
