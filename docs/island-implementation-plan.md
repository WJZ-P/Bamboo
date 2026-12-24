# 岛（多 region）的实施计划

> **状态：已确认（2026-11-17），按第 6 节实施；第 0–10 步已完成（2026-11-18），多岛缺省打开；剩第 11 步（长时间压力和调参）。** 用户对第 9 节八件事的答复逐条记在第 9 节：
> 第 1–6、8 条照建议定，**第 7 条改成「新模式默认开启」**（分离驱动和多岛各自在引入它的那一步验收通过后缺省就开，
> 精确 / 齐步模式保留为配置项，供对拍和测试显式选用），第 6 节的表和 6.1 / 6.2 已按它调整。
> 原轮只交文档和基线，主循环、`Region`、`Global`、Director 的结构都没动；第 0 步另外修了实体拾取的一处全表扫描
> （性能修复，行为逐位不变），见第 6 节第 0 步和 `docs/performance-optimizations.md` 第 19 节。
> 「岛」就是总设计稿（`docs/world-model-design.md`）里的 region，叫法沿用 `docs/multi-region-tick-design.md`。
> 本计划落实总设计稿第 16 节的第 4、5 步（第 6 节的形成、调度、两种时间、合并拆分、离境和到达、全局状态）。
> 基线数字在 `docs/profiling.md` 第 14 节。
>
> 标注约定同总设计稿：`[事实]` 有来源，`[推导]` 推导写在原地，`[判断]` 可以被推翻。

## 0. 结论

1. **玩家分散时岛的收益接近线性。** `islands-K` 基线里每组每刻 2.5–3.1 ms，以后留在主控上的串行段只有 0.02–0.04 ms；同一轮里「K 组各自单独跑」的上限是 2.00× / 3.44× / 8.18×（K = 2 / 4 / 8，`docs/profiling.md` 14.2）。第 0 步修掉实体阶段的 O(K²) 之后，同轮复测上限变成 1.42× / 3.80× / 6.09×（`docs/performance-optimizations.md` 第 19 节）；基线那一行保留作历史对照，后续步骤请用修后数字比。
2. **前 7 步都只有一个岛**；第 1–5 步行为和现在逐位一致，第 6、7 步在精确（齐步）模式下逐位一致（精确模式的全部对拍、探针、`BAMBOO_TEST_LOADED` 测试都还能当验收），第 7 步验收后缺省改成分离驱动（交付晚一刻）。第 8 步起才出现多个岛，先「只算不用」，第 10 步上线并在验收后缺省打开。要求逐位一致的测试、对拍、探针一律**显式**选精确模式，不依赖缺省值（第 9 节第 7 条）。
3. **玩家的视野永远不跨两个岛** `[推导，见 4.2]`：玩家能看到的区块都是他自己的票加载的、和他所在区块连通，按不变量必然在同一个岛。所以实体追踪、方块广播、区块发送都不需要跨岛；跨岛的只有离境 / 到达、全局状态、聊天、命令。
4. 第 1 步已有的 `split_off` / `absorb` 只覆盖「单元」那四类表，**岛的拆合还缺**：区块柱和光照、实体表、`TickLevels`、玩家及跟着玩家走的表、实体追踪的配对、绝对时刻的平移、整批搬运（不逐柱重算邻居段计数）。见第 3.3 节。
5. 对总设计稿第 6 节（和第 16 节）有 8 处修改建议（第 8.2 节），最重要的两条：岛按**票想要加载的区块**（等级 ≤ 33）划分，而不是按已交付的区块；`time_offset` 不放在每个区块上，**合并时按两岛时钟差平移被吸收方的绝对时刻**。
6. ~~基线里发现一个单岛也该修的问题：一个大 `Region` 里掉落物的实体阶段超线性
   （每个每刻 3.5 µs → 6.3 µs，K = 1 → 8）。~~ **第 0 步已做完**：原因是
   `drops.rs::pickup_for` 每名玩家每刻全表克隆 `EntityStore` 找能捡的物品，
   总量 O(K²)；改用已有的空间索引后修后单价 1.99–2.89 µs、与 K 无关，
   `islands-8` 的 `entities` 阶段 12.891 → 4.364 ms，K 组独立跑的上限
   8.78× → 6.09×。见 `docs/profiling.md` 14.3 第 2 条和
   `docs/performance-optimizations.md` 第 19 节。第 0 步的结论不改变下面 1–11 步
   的顺序，只是把「拆成 K 个岛」的收益里来自「表变小」的那部分先消掉。

**拍板的结果**在第 9 节（2026-11-17 确认）。

---

## 1. 现状 `[事实]`

- 一条世界线程（`crates/mc-bamboo-server/src/server.rs` 起的 `bamboo-world`）跑 `World::run`；`World { global, region, inbox, host, pacer, ticket_centers, player_directions, player_demand, director_tick, save, … }`（`crates/mc-bamboo-game/src/world.rs:146-177`）。
- 入站是**一条**全服共用的 `mpsc::Receiver<Inbound>`（`Join` / `Request` / `Latency` / `Leave` / `WhitelistReload` / `ConsoleCommand` / `Shutdown`），世界线程每刻按到达顺序一次排空（`world.rs` 的 `process_inbox`）。没有序号，顺序就是通道顺序。
- 出站：每名玩家一个 `PlayerSink`，**只有世界线程写**，放在 `Region.links` 里；全服广播是 `region.links.broadcast`。
- Director 和宿主（`director_host.rs`）在世界线程上；`pump` 一直跑到收敛，**中途直接拿 `&mut Region` 交付 / 收回**（`flush_region_mail_into` → `region_message` → `Region::deliver_column` / `reclaim_columns`）。票的变化在收包阶段就同步跑到底，内联执行器下同一刻就能交付。
- `Region` 已经有调度时钟 `RegionTick`（`region.rs:109-138`），但**方块侧的计划刻用的是全局 `GameTime`**：`interaction::run_block_ticks(region, global.time())`（`world.rs:737`）把它塞进 `BlockTicks.now`，`World::game_time()` 读的就是它；红石缓存那条路径却用 `region.tick`（`interaction.rs:122,149`）。两套时间现在恰好同步增长，所以没出过错。
- 实体 ID：玩家来自服务端的 `static NEXT_ENTITY_ID`（`mc-bamboo-server/src/players.rs:35`，从 1 开始）；非玩家实体来自每张 `EntityStore` 自己的计数器，从 `FIRST_ENTITY_ID = 1 << 24` 开始（`mc-bamboo-blocks/src/entity/store.rs:361`）。两个岛各有一张表就会撞号。
- Director 里已经有 `RegionId = u32` 和 `Owner::Region(RegionId)`（`mc-bamboo-world/src/director/state.rs:35-52`），现在恒为 0；没有「区块 → 岛」的索引。

---

## 2. 状态归属清单

「以后归谁」：**主控** = 主控线程上的 `Global` + Director 宿主；**岛** = 某个 `Region`。
「多岛时怎么读写」里的「快照」指主控每刻发布、岛在 tick 开头取一次的只读 `GlobalView`（最多旧一刻）；「效果」指岛在一刻里攒下、交回时由主控按到达顺序应用的 `GlobalEffect`。

| # | 状态 | 现在放在哪 | 以后归谁 | 多岛时怎么读写 |
|---|---|---|---|---|
| 1 | 世界时间 `GameTime` | `Global.time`（`global.rs:34`），`advance_time` 每刻 +1 | 主控 | 主控固定 20 TPS 推进；岛从快照读（存盘、`/time query gametime`） |
| 2 | 昼夜时钟 `Clock` / `end_clock` | `Global.clock` / `end_clock` | 主控 | `/time`、`/tick` 类命令在主控执行；`SetTime` 帧由主控生成，经各岛信箱发给玩家 |
| 3 | 岛的模拟时间 | `Region.tick: RegionTick`；`BlockTicks.now`（现在喂的是 `GameTime`） | 岛 | 岛自己推进；见第 5 节 |
| 4 | 天气 | `Global.state().weather`；`weather::advance(&mut global, &region)` **用 `region.random` 取数**；`Region.block_weather` 是快照 | 主控 | 快照；多岛时主控要有自己的随机源（差异，见 8.2 第 6 条） |
| 5 | 游戏规则 | `Global.rules` 权威；`Region.block_rules`、`send_command_feedback` 等四个布尔是快照 | 主控 | 快照；`/gamerule` 在主控执行 |
| 6 | 世界边界 | `Global.world_border` 权威；`Region.world_border` 快照（`publish_border`） | 主控 | 已经是快照模型，不变 |
| 7 | 难度、出生点、默认模式、种子 | `Global.state()` | 主控 | 快照；命令在主控执行 |
| 8 | 计分板、队伍 | `Global.scoreboard`；`tick_criteria(&mut region)` 每刻读玩家；聊天读发送者的队伍前后缀、`/tellraw` / `/title` 读分数（第 5a 步核对时补） | 主控 | 岛把六个只读准则的变化作为效果交回（第 5b 步起每名玩家的 `lastRecorded*` 放在 `Player` 上，同官方）；聊天和文本命令读快照；计分板帧由主控生成、经信箱下发 |
| 9 | Boss 栏 | `Global.boss_bars`，进服时 `on_join` | 主控 | 同上 |
| 10 | 玩家列表（Tab）、延迟 | `Global.roster`；`Inbound::Latency` 直接写 Global；每 601 刻广播 | 主控 | 进出、换模式是效果；延迟消息走主控队列；广播帧经信箱 |
| 11 | 管理名单（op / ban / 白名单）、闲置踢出 | `Global.admin`；本刻的变化攒在 `Region.admin_changes`；`tick_idle(&mut global, &mut region)` | 主控 | 名单命令在主控执行；玩家的权限等级变化作为消息发给玩家所在的岛；闲置时限从快照读，踢人在岛里做 |
| 12 | 聊天、签名聊天 | 每名接收者的 `player.chat.next_index` / `cache`（`secure_chat/deliver.rs:75-82`）、发送者的链状态，都在 `Player` 上；刷屏计数在 `Player` | 岛（跟着玩家） | 发送者所在岛校验签名后，把消息作为效果交给主控，主控扇出到每个岛，**各岛给自己的玩家逐个打包**（每名接收者的索引和缓存只由他所在的岛改）；跨岛的接收者晚 ≤ 1 刻 |
| 13 | 命令 | 全部在世界线程以 `(&mut Global, &mut Region)` 执行；控制台命令也是 | 分三类 | 见 4.4 |
| 14 | 实体 ID | 玩家：服务端静态原子计数；非玩家：每张 `EntityStore` 从 `1 << 24` 计数 | 进程级 | 改成一个共享的原子分配器（见 8.2 第 4 条）；不存盘，所以不影响存档 |
| 15 | 随机源 | `Region.random`（方块逻辑和天气）、`sound_seed_generator`、`loot_sequences`（`RandomSequences::new(0)`，不存盘）、`/random` 和 `/loot` 用的按世界种子建的序列（原在 `WorldState.sequences`，第 5b 步搬到 `Region.random_sequences`）；实体各自带随机源 | 岛 | 拆分时按岛的起源 section 派生，合并时留大的那个；天气另用主控的（第 9 步核对：取数的地方和待定的几处见 3.3「岛的随机源」） |
| 16 | Director、票表、停放表、IO、计算池、存盘队列 | `World.host`（`DirectorHost`） | 主控 | 不变；交付 / 收回改成发到岛的信箱 |
| 17 | 玩家票中心、移动方向、需求快照 | `World.ticket_centers` / `player_directions` / `player_demand` | 主控 | 岛每刻在交回的报告里带上「哪些玩家跨了区块」 |
| 18 | 每区块的 tick 档位 | `Region.tick_levels: TickLevels` | 岛 | `LevelChanged` 按区块归属路由到岛 |
| 19 | 区块柱和带位置的表 | `Region.chunks` / `block_ticks` / `block_events` / `block_entities` / `redstone` / `containers` / `block_items` / `command_blocks` / 讲台的书 | 岛 | 岛独占 |
| 20 | 运行时光照 | `ChunkStore` 里，`run_light_updates` | 岛 | 岛独占；不同岛的区块不相邻，光传不过去 |
| 21 | 实体、实体追踪、玩家网格 | `Region.entities` / `entity_tracking` / `player_grid` | 岛 | 岛独占（4.2：视野不跨岛） |
| 22 | 待广播的方块 / 光照变化 | `Region.block_changes` / `light_changes` | 岛 | tick 边界一定是空的 |
| 23 | 存盘 | `World.save: SaveSession`；`Region.dirty`；`host.save_loaded_dirty(&mut region)` 借 region 拍快照 | 主控编排，岛编码 | 主控在岛交回时给出「这次要拍哪些区块」，岛在下一刻末尾用 `encode_loaded_column` 编好随报告交回；`/save-all` 等所有岛都交回后过栅栏 |
| 24 | 红石缓存 | `Region.redstone_cache` | 岛 | 拆合时直接丢 |
| 25 | 单元划分统计 | `Region.partitioning` | 岛 | 拆合时重建 |
| 26 | 剖析器 | `Region.profiler`，宿主也往里记子项 | 每岛一份 + 主控一份 | 报告按岛分开打，另出一份合计 |
| 27 | 节拍 | `World.pacer`、`Schedule`（落后 2 秒内连续追赶） | 主控（Global 的 20 TPS）+ 调度器（每岛截止时间） | 见第 5.2 节 |
| 28 | 出站缓冲 | `Region.links` | 岛（跟着玩家） | **只有玩家所在的岛写他的 sink**；主控产生的帧经信箱 |
| 29 | 菜单、讲台视图、告示牌编辑者 | `Region.menus` / `lecterns` / 告示牌表 | 岛（跟着玩家或位置） | 玩家离境时一起搬 |
| 30 | 视距、人数上限、正版验证、会话公钥 | `Region` 字段（只读配置） | 主控 | 只读，`Arc` 共享或进快照 |
| 31 | 对端 IP、最后操作时刻 | `Region.peer_ips` / `last_action_millis` | 岛（跟着玩家） | 随玩家搬 |
| 32 | 存盘请求、`save-on/off` | `Global.save_requests` / `save_auto` | 主控 | 不变 |
| 33 | `director_tick`、待回复的 `/save-all` | `World` | 主控 | 不变 |
| 34 | 压测钩子 | `World.bench_hooks`，直接改 `Region` | 测试专用 | 多岛时按位置找岛 |
| 35 | 聊天时钟 `clock_millis` | `Region`（测试可固定） | 岛 | 测试专用 |

**和总设计稿 6.6 不一致或者它没覆盖的**：

1. **天气用的是世界随机源**（官方 `ServerLevel.advanceWeatherCycle` 用 `this.random`，Bamboo 照做，`weather.rs`）。6.6 把天气列为「从快照读」，没说谁推进、用谁的随机数。多岛时主控需要自己的随机源，天气的随机序列和精确模式不同。
2. **全局帧怎么到玩家**：6.6 只说「Global 每刻发布快照」。现状是 `Global` 的方法返回帧、由世界线程写进 `region.links`。多岛时必须坚持「一名玩家只有他所在的岛写」（否则同一名玩家的包会乱序，比如 Tab 列表的加入排在实体生成之后），所以主控的帧要经岛的信箱。
3. **签名聊天的接收方状态**（每名接收者的消息索引和签名缓存）6.6 没提。它决定了聊天必须「主控扇出、各岛打包」，不能由发送者的岛直接写别人的缓冲。
4. **实体 ID**：6.6 写「Global 给每个 region 预发号段」。现状玩家已经用一个进程级原子计数器，实体 ID 不存盘，一个共享原子数比号段简单（8.2 第 4 条）。
5. **战利品随机序列**：6.6 写「按（种子、序列名、region 起源 section）派生」；现状是 `RandomSequences::new(0)`、不存盘、平坦世界种子 0。官方存在 `data/random_sequences.dat` 里。这是一个和岛无关的现有缺口，拆岛时照 6.6 派生即可。
6. **存盘快照要借活的 region**：`save_loaded_dirty` / `snapshot_all_dirty` 现在在世界线程上直接读 `Region`。6.6 没写，改法见上表第 23 行。
7. **计分板的六个只读准则**每刻读所有玩家（`tick_criteria(&mut region)`），**闲置踢出**同时读写两边，**延迟广播**在 Global 里攒、在 region 里发。这三处是 `(&mut Global, &mut Region)` 函数，要拆成「岛算、交回效果」。
8. **控制台命令**没有岛，归主控执行。
9. **`Region` 里的配置字段**（视距、人数上限、正版、会话公钥）总设计稿 4.4 说要搬去 Global，还没搬。

---

## 3. 岛的形成、合并、拆分怎么接在 Director 上

### 3.1 谁、在什么时点保证「不同岛的已加载区块不相邻」

- **分区器住在主控里、紧挨着 Director**，是唯一知道「区块 → 岛」的地方（总设计稿第 2 节「这张表只有主控读写」）。
- **划分的依据是票想要加载的区块**，即两套等级里加载等级 ≤ 33（`generation_status` 给出 `Full`）的区块，再并上 `Owner` 是 `Delivering` / `Region` / `Reclaiming` 的区块（还没收回的）。这比 6.1 的「已交付或正在交付」大，好处是：
  1. 合并在生成期间就发生，而不是卡在交付的路上（生成要好几刻，合并只要等一刻）；
  2. 玩家的方形视野不会因为中间几个区块还没生成好而被误判成两块。
- **时点**：Director 每次 `run_updates()` 产出的全部 `LevelChange`（连同 `classify` 的结果；`Promote` / `Demote` 也会跨过 ≤ 33 的边界）就是分区器的输入，再加上 `Deliver` / `Reclaim` / `Delivered` / `Returned` 带来的 owner 变化，在同一次 `pump` 里更新 section 计数。任何一个 section 从空变非空时查它周围切比雪夫距离 ≤ 2 的 section：
  - 一个岛都没有 → 这个 section 归一个新岛（空岛，还没有区块，可以先接玩家，见 4.1）；
  - 恰好一个岛 → 归它；
  - 两个以上 → 登记一次**待合并**，这些 section 暂时记在编号最小的那个岛名下。
- **交付前检查**：`RegionMessage::Deliver` 带上目标岛编号；宿主在把交付放进岛信箱之前查「目标岛有没有待合并」。有的话这条交付留在 Director 的邮件队列里（现有的 `MailBudget` 本来就允许交付跨刻），等合并完成再发。这一条保证**任何时刻已交付的区块之间不相邻**，即使合并还没做完。
- **断言**：调试构建在主控每次处理完交回时断言「任意两个岛的已交付区块切比雪夫距离 > 1」「每个 `Owner::Region(id)` 的区块恰好在岛 `id` 的表里」。

### 3.2 合并和拆分的流程

**合并**（交付会让两个岛靠得太近时先合并再交付）：

1. 分区器登记待合并 `{A, B, …}`，阻止发往这些岛的、会落在合并区域的交付（3.1）。
2. 调度器不再给其中已经停放的岛派新的一刻；正在跑的等它交回（最多等一刻）。
3. 全部停放后，主控在自己线程上把小的倒进大的：`A.absorb_island(B, time_delta = A.now − B.now)`（3.3），然后改 Director 里这些区块的 `Owner::Region(A)`、改玩家 → 岛的路由表、岛的代数加一。
4. 放行被阻止的交付，A 重新排队。

合并的耗时算在两个岛的这一刻上，目标 < 5 ms（总设计稿 1.2「不顿挫」）。要先量（第 7 节第 3 条）。

**拆分**（只是优化，要迟滞）：

1. 分区器每 20 刻对每个岛的 section 图做一次连通性检查（增量：只看最近有 section 变空的岛）；两块之间切比雪夫距离 ≥ 4 并持续 200 刻（10 秒）才拆。
2. 等岛停放，主控按连通块把区块、实体、玩家分给新岛：`A.split_off_island(chunks, players) -> B`；新岛的随机源按起源 section 派生（6.4），红石缓存、单元划分、编码缓存重建。
3. 改 `Owner`、路由表、代数。

### 3.3 第 1 步的 `split_off` / `absorb` 够不够

`[事实]` 第 1 步交付的是「单元」级的拆合：`BlockTicks` / `BlockEvents` / `BlockEntities` / `RedstoneMemory` 的 `split_off` / `absorb`，加上游戏层 `Region::split_off_unit` / `absorb_unit`（容器、`block_items`、命令方块、讲台的书）。另有按区块整盒取放的 `take_columns` / `insert_column`（含 `ChunkStore` 柱、光照、实体）。

拆岛的时候拿它们当零件**还缺这些**（第 9 步全部补上；「单元编号的高位」一行改了做法，见表下「第 9 步做完以后」）：

| 缺什么 | 为什么 | 怎么补 |
|---|---|---|
| 区块柱整批搬 | `ChunkStore::take_column` / `insert_column` 每柱都按目标世界重算这一柱和 8 个邻居柱的 26 个段状态。按不变量，被搬走的一整块和留下的区块不相邻，这些重算全是空操作，但每柱都要付 | `ChunkStore::split_off(chunks)` / `absorb`，前置断言「边界外一圈都不在」，跳过邻居重算 |
| 实体表整批搬 | `EntityStore::take_chunk` 是逐区块的 | `EntityStore::split_off(chunks)` / `absorb`，按 uid 保序；合并后行号重排 |
| `TickLevels` | 每区块的 31/32/33 档位和由此算出的三个 tick 集合在 `Region` 里，不在任何拆合接口里 | 按区块集合拆合；因为不相邻，半径 1 / 2 的邻域不跨岛，不用重算 |
| 玩家和跟着玩家走的表 | `players`、`player_grid`、`links`、`menus`、讲台的视图、`peer_ips`、`last_action_millis`、玩家的实体同步状态 | 按玩家集合拆合 |
| 实体追踪的配对 | `EntityTracking` 是全 region 一张 `BTreeMap<i32, TrackedEntity>`，`seen_by` 是玩家集合。**清空重建会重发生成包，玩家看得见** | 按实体所在区块拆，`seen_by` 原样带走（4.2 保证配对不跨岛） |
| 绝对时刻平移 | `BlockTicks::absorb` 取两边 `now` 的较大值（`ticks.rs:745-787`），两个时钟不同的岛直接合会把一边的计划刻整体提前或推后 | 每类带绝对时刻的表加 `rebase(delta)`，合并前先把被吸收方平移到吸收方的时钟（第 5.1 节列了全部） |
| 脏集合、编码缓存 | `Region.dirty`、`chunk_cache` | 脏集合按区块拆；编码缓存直接丢 |
| 单元编号的高位 | `TickOrder` / ticker ordinal 的高位是单元编号 | 岛编号复用这一位段，合并后全局顺序确定，和第 1 步的设计一致 |
| 跨区块的方块实体关注 | `watchers_cross_chunks` | 按不变量不可能跨岛；拆的时候断言 |

已经够用的：四类单元表的拆合（含按入队序号稳定归并）、`RegionColumn: Send`、光照的「装进不同邻居中间」逻辑（整批搬时用不上）。

#### 第 9 步做完以后（2026-11-17）：岛上每一类数据的拆合

入口是 `Region::split_off_island(chunks, players, random)` / `absorb_island(other, delta)`（`region/island_split.rs`）和岛这一层的 `Island::split_off_island` / `absorb_island`（`island.rs`）。拆的时候新 `Region` 用结构体字面量逐个字段给出、合的时候把被吸收方逐个字段解构，以后给 `Region` 加字段而没决定怎么拆合，编译就不过。清单按代码重新搜过（`Region` / `Island` 的全部字段、各张表自己的全部字段、`thread_local!` / `static`、所有存绝对时刻的字段），不是照抄第 2 节。

前提（断言）：只在 tick 边界、岛停放、交回已经处理完（`effects` / `replies` 为空）时做；岛这一层先把攒着的光照算完；两部分的已加载区块切比雪夫距离 ≥ 3（`ISLAND_GAP`：实体看半径 2 的邻居是否已交付，分区器给的间隔 ≥ 8）；视野不跨岛（4.2，调试构建断言：搬走的玩家只被搬走的玩家看见）。拆分时两边时钟相同，不平移；合并前被吸收方整体 `rebase_clock(delta)`（`delta = 吸收方.now − 被吸收方.now`，第 3 步的入口，现在有了正式调用者，去掉了那些 `expect(dead_code)`）。

| 类别（测试里的 `IslandPart`） | 拆 | 合 | 平移 |
|---|---|---|---|
| 区块表 `Chunks`：方块、两层光照（引擎的存储和给别人读的一份）、版本号、原样起点、已加载登记、存盘的两个改动集合、还没发出去的光照变化 | 按区块整批搬，**不逐柱重算邻居段状态**（断言搬走的每个已加载区块的 8 个邻居要么也搬、要么没加载）；按要搬的个数预留容量；版本号原样带走，两边的版本号计数器照抄、接着往上发 | 并；断言两边不相邻、不重叠；版本号计数器取较大值、`lowest_section` 取较小值 | 无 |
| `TickLevels`：档位、方块 / 实体两个集合和它们的有序版、随机刻集合、待交出的成员变化 | 按区块搬，不重算（隔 ≥ 3 时没有邻域跨两部分） | 并 | 无 |
| 计划刻 `BlockTicks`：主队列和搁置表（方块、流体）、`scheduled` 去重集、移动活塞的 `lastTicked`、`ChunkActivity` 的标记和本刻清单 | 按区块；**新岛不占新的单元编号**，`unit` 和顺序号计数照抄，两边从同一个值接着往上数 | 按（时刻、优先级、顺序号、位置）归并；断言排序键不撞 | `trigger_tick`、`lastTicked`、最近排刻时刻、`now` |
| 方块事件 `BlockEvents` | 按区块，保留入队序号 | 按序号归并 | 无 |
| 方块实体 `BlockEntities`：内容、槽位、ordinal 运行顺序、睡眠分桶和 `wake_at`、位置表（拆完指向新表压紧后的下标）、按区块索引、关注表 `Watchers` | 按区块；`next_ordinal` / `next_id` 照抄；关注表真的分开，两边的段集合都记成「变过」 | 两边拆开以后新登记的 ticker 可能撞 ordinal：撞了就按（ordinal，吸收方在前）从 0 重新编号，每个岛自己的运行顺序不变；没撞时原样 | 表的 `now`、睡眠分桶、`wake_at`、漏斗和三种机器的 `Sleep`（第 3 步） |
| 红石记忆 `Redstone`：比较器、书架、唱片机、合成器两张、讲台页码、火把记录 | 按位置；火把记录保持先后 | 并 | 火把时刻 |
| 容器 `Containers`、方块组件 `BlockItems`、命令方块 `CommandBlocks` | 按位置 | 并 | 容器的 `recheck_at` |
| 讲台 `Books` / `LecternViews`：书、打开的讲台视图、待发格子 | 书按位置；视图和待发格子按玩家（断言视图的讲台在同一边） | 并 | 待发格子的 `deliver_at` |
| 实体表 `Entities`：主表、行号、uid 索引、按类型 / 硬碰撞两个子索引、空间网格、不认识的保留条目、关注段集合、还没交出去的位置事件 | 只扫一遍主表，搬走的行在新表重新分配行号（外面看不见）、子索引和网格在新表里建；保留条目按 `Pos`；关注段集合两边各抄一份（多出来的段只会多报一次位置事件，方块实体表再按真实关注盒筛）；位置事件按盒子所在区块；**ID 分配器共用，不重新取号** | 按 uid 升序放进来；断言共用一个分配器、uid 不重复 | 无（`age` 等都是相对量） |
| 离场生物留下的待发事件 `DepartedMobEvents`（`EntityStore.departed_mob_events`，第 10 步 c 段前提补的第 25 类） | 按**生物离场时所在的区块**分（条目里记着那个区块）。实体行已经离表，按 uid 找不到它在哪边，原来「按搬走的 uid」的写法永远把它留在原岛 | 并；断言 uid 不重复 | 无（事件不带绝对时刻） |
| 实体追踪 `EntityTracking` | 按实体（搬走的网络 ID）跟着走，`seen_by` 原样带走，不清空重建；实体已经没了、等着下一刻发移除包的条目跟它的观察者走 | 并；断言不重复 | 无 |
| 待存标记 `Dirty`、待广播的光照 / 方块变化 `LightChanges` / `BlockChanges` | 按区块（后两类在 tick 边界通常是空的） | 并 | 无 |
| 区块包缓存 `ChunkCache` | 原岛丢掉被拆走的那部分，新岛从空的开始 | 被吸收方的丢掉 | 无 |
| 玩家表 `Players`（`Player` 整个搬：传送确认、实体同步、已发区块、聊天链和签名缓存、入站队列、玩家自己的随机源等） | 按玩家 | 并；断言一名玩家不在两个岛上 | 传送确认的 `sent_at` |
| 玩家网格 `PlayerGrid`、出站链路 `Links`（含没刷出去的缓冲）、菜单 `Menus`、对端 IP `PeerIps`、最后操作时刻 `LastAction` | 按玩家；`Links` 断言出站信箱关着、空着 | 并（网格按玩家编号） | 无（最后操作时刻是墙上时钟毫秒） |
| 管理名单的本刻改动 `admin_changes` | 留在原岛（全局的，由主控交回时取走） | `merge` | 无 |
| 四个随机源（`Level.random`、音效种子源、战利品序列、实体种子源） | 调用方给（`IslandRandom`，按（世界种子，起源 section，建岛时的全局游戏时间）派生），见下「岛的随机源」 | 留吸收方的，被吸收方的丢掉 | — |
| 红石缓存、单元划分统计、剖析器 | 新岛从空的开始（照抄配置和开关） | 红石缓存在平移时已经换成空的；单元划分重建；被吸收方的剖析器丢掉 | 缓存直接换空（第 3 步） |
| 岛的时钟、视距、人数上限、正版验证、会话公钥、聊天时钟、全局快照、区块包模板 | 照抄 | 留吸收方的 | 时钟 |
| 岛这一层：区块信箱（待交付的盒子、待收回的位置）、存盘名单 `SavePlan`、存盘报告 `SaveReport` | 按区块；信箱预算照抄、本刻计数从零；名单的剖析指标留原岛、`drain` 照抄 | 接在后面（名单里「放回改动集合」那份绝不能丢）；信箱断言同一个位置不在两边 | 无 |
| 岛这一层：排队的全局改动、回执、状态 | 断言为空 / 停放 | 同左 | — |

**按代码重搜时补的**（第 2 节和上一张表没写）：岛这一层的区块信箱、存盘名单和存盘报告；方块实体的关注表；实体表的保留条目、关注段集合和位置事件；`TickLevels` 待交出的成员变化；光照引擎里还没发出去的变化；`ChunkActivity`；讲台的待发格子；管理名单的本刻改动；每个实体的随机源由网络 ID 派生（见下第 4 条）。核过、不用管的：线程局部的 `SLEEP_CLOCK`（每次读访问前从表的 `now` 重设）；`taken` / `taken_snapshots` / `pending` 这几张实体表的 tick 内暂存（tick 边界为空，`ready_to_move_chunks` 守着）。

**改了做法的一行**：「单元编号的高位，岛编号复用这一位段」**没有照做**。计划刻和方块实体的新岛都不占新的单元编号，计数器照抄、两边接着往上数：同一个位置的刻只由当时拥有它的岛排，而它的计数总不小于这个位置用过的任何顺序号，所以合并后排序键仍然唯一、每个岛自己的先后不变；方块实体的 ordinal 两边可能撞，合并时重编号。这样不会有 24 位用完、岛编号复用后撞号的问题。两个岛之间同一（时刻、优先级）上的先后按顺序号交错，和从没拆过时不一定相同——这正是 6.2「分开跑」允许的。

**还不在这一步、第 10 步接运行时要做的**：宿主里按岛分开的**邮筒**（主控已经投出、岛还没收的交付 / 收回 / 换档）拆合时要按区块改投到新岛，Director 的 `Owner::Region`、玩家 → 岛的路由表、岛的代数跟着改；拆合本身只碰岛。

#### 岛的随机源（第 9 步核对，**有几处要审阅人拍板**）

岛上现在的随机源和取数的地方：

| 随机源 | 谁取 | 拆 / 合现在怎么做 |
|---|---|---|
| `Region.random`（官方 `Level.random`） | 随机刻和方块逻辑（经 `interaction/level.rs` 的 `World::random`）、方块掉落（`block_drops.rs:55`）、容器战利品的兜底（`container_loot.rs:165`）、不带序列的 `/random`（`command/random.rs:49`）、`/loot` 的兜底（`command/loot.rs:380`）、`/playsound` 的种子（`command/playsound.rs:76`）、`/weather` 的时长（`command/weather.rs:60`）、**天气推进**（`weather.rs:28`） | 新岛由调用方给；原岛接着用自己的；合并留吸收方的 |
| `sound_seed_generator` | 音效种子（`interaction.rs:532`） | 同上 |
| `loot_sequences`（`RandomSequences::new(0)`） | 方块掉落、容器战利品、`interaction/level.rs` 的战利品 | 同上 |
| `random_sequences`（按世界种子建的按名序列） | 带序列的 `/random`、`/loot`（`command/random.rs`、`command/loot.rs:390`） | **第 10 步挪到主控**（`Global.random_sequences`，全世界一份），不再随岛拆合 |
| 岛的实体种子源（`EntityStore.seeds`）和每个实体的 `JavaRandom` | 实体生成或读盘放进岛时取一个 `nextLong` 当种子；实体自己的逻辑用自己的随机源 | **第 10 步改**：新岛的种子源是 `IslandRandom` 的第四个源，和另外三个一起派生（见下「第 10 步定下的做法」），不再掺原岛种子源的状态；原岛不动，合并留吸收方的；取过的种子留在实体身上、跟着实体走 |
| 每名玩家的随机源 | 掉落散布、砂轮等 | 跟着玩家走 |

`IslandRandom::derive(base, origin)` 给了「只由（`base`，起源 section）派生、和原岛的随机状态无关」的一种具体做法（四个源各取一条 SplitMix 流，两个按名序列沿用世界种子、`salt` 按起源 section 派生），但**拆合本身不替调用方选**：`split_off_island` 只收一份 `IslandRandom`。离线测试按 6.2 第 2 条的前提避开了随机数（`randomTickSpeed = 0`、机器不取随机数、指纹里实体的随机源和网络 ID 清零）。要定的：

1. **6.2 和总设计稿 6.4 矛盾**。6.2 第 1 条要「岛的随机源只由岛自己的起源 section 派生，不依赖拆分的先后」；总设计稿 6.4 写的是拆分时「随机源按 section 坐标顺序**从原来的**派生」，结果取决于原岛的随机状态、也就是拆分的先后。只能留一个。
2. 如果选「只由起源 section 派生」：**起源 section 是什么**没有定义（建议：拆分那一刻岛的 section 集合里按（x，z）最小的那个）；`base` 取什么（世界种子？）；**原岛要不要也重新派生**（它的起源可能变了；不重派，原岛的状态仍然依赖历史，严格说 6.2 第 1 条就不成立）；合并后的岛要不要按新起源重派。每次拆合都重派，等于每次拆合都把随机流重置一次。
3. **按名序列**（`/random ... <序列>`）。官方是全世界一份、存在 `random_sequences.dat`。现在拆分时新岛拿到新派生的一份，玩家被拆到新岛后同名序列从别处重新开始；合并时被吸收方的序列进度丢掉。另两种做法：拆分时两边各抄一份（两个岛会出同样的数），或者把按名序列挪到主控、带序列的 `/random` / `/loot` 改成全局类命令（改 4.4 的分类）。
4. **实体的随机源：已定，已实现（2026-11-17，生物第 2 步第二段）。** 原来按网络 ID 派生；网络 ID 用世界共享的分配器（第 2 步），多个岛交替取号以后同一个实体在「拆开跑」和「一起跑」里拿到的 ID 不同，行为就不可复现。现在**实体生成时从它所在岛的实体种子源取一个 `nextLong` 当种子**，读盘的实体在放进岛的实体表时同样取（`EntityStore::insert_chunk`，刚解码的盒子按行的先后重新取号、取种子；在岛之间整盒搬的盒子原样放回）。官方每个实体是不带种子的 `RandomSource.create()`，所以这不偏离官方。
   - 种子源是实体表自己的一个 `JavaRandom`（`EntityStore.seeds`，缺省种子 `ENTITY_RANDOM_SEED`），**不是** `Region.random`：从 `Level.random` 取数会让方块逻辑、掉落散布这些和官方逐位对拍的世界随机序列错开。它在实体表上，所以岛拆合（`region/island_split.rs`）不用动：拆分时新岛的种子源由原岛种子源的状态和搬走的最小区块搅出来、原岛的不动（拆了马上合回来逐位相同），合并留吸收方的；取过的种子就在实体身上，跟着实体走。新岛种子源依赖拆分时原岛种子源的状态，这一点和第 1、2 条一起等定（要「只由起源 section 派生」时把这一处换成起源 section 即可）。
   - 对拍：`entity-oracle` 的官方一侧照同一个种子源给新生成的物品取种子（第 k 个生成的实体取第 k 个 `nextLong`）；`mob-oracle` 的牛仍由场景显式给种子，新生成的小牛、掉落物、经验球按种子源取。三套对拍 0 不一致。顺带修了一处被新种子暴露出来的旧差异：物品卡在方块里时官方 `Entity.move` 走 `noPhysics` 分支直接穿过，Bamboo 原来照常做碰撞（`item_hopper`）。
   - 测试：`entity_seeds_do_not_depend_on_network_ids`（另一张表交替取号，种子序列不变；改回按 ID 派生就失败）、`disk_boxes_take_fresh_ids_and_seeds_and_live_boxes_keep_theirs`（读盘的两个盒子占位 uid 相同也不撞号——原来会撞）。
5. 天气用岛的随机源：第 10 步按 8.2 第 6 条给主控自己的随机源，已经定了，这里只是再列一次。

**第 10 步定下的做法（2026-11-18，取代上面第 1、2 条和第 4 条里「新岛种子源由原岛状态搅出来」）**：

- **四个源一起派生**：`Level.random`、音效种子源、战利品序列（`loot_sequences` 的 `salt`）、实体种子源都由 `IslandRandom::derive(世界种子, 起源 section, 建岛时刻)` 给出，各取一条 SplitMix 流。起源 section 是新岛的 section 集合里按（x，z）最小的那个；建岛时刻是拆分 / 新建那一刻的**全局游戏时间**（`GlobalView.time`，主控每刻发布、所有岛相同，不是岛的时钟）。结果只取决于这三个输入，不取决于拆合的先后，也不掺原岛任何随机源的状态。
- **为什么要加建岛时刻**：只用（世界种子，起源 section）时，同一块地方拆出来、并回去、再拆出来，起源相同，新岛把上一次那串随机数从头重放：实体种子重复，牛的 UUID（取自实体自己的随机源）就和上一次那头撞上，那头还活着时 `/summon` 报 `commands.summon.failed.uuid`、刷怪蛋同样失败；`Level.random`、音效种子、战利品序列也会重放。加上建岛时刻以后，重拆发生在不同的刻，就不会重放。
- **同一刻同一起源派生两次**：会拿到完全相同的随机源。分区器有 200 刻拆分迟滞，正常运行碰不到；`Islands::note_derivation` 用 `debug_assert!` 抓（测试和调试构建失败），正式构建不 panic。只装一名玩家或一批越界实体、马上并进别的岛的临时小岛不算建岛，它们的随机源在合并时丢掉，不登记。
- **空着的岛接手一块**（一直在的家岛空了以后被分区器复用编号）：等于新建，随机源换成派生的那份。
- **合并**：吸收方留自己的，被吸收方的丢掉。这满足「只取决于三个输入」：吸收方的随机源是它建岛时派生的，之后只被它自己岛上的事推进过，没有掺进被吸收方的状态；被吸收方的序列进度丢掉，它的那一部分以后从吸收方的流里取数。合并后的岛不重派（重派等于每次合并都重置随机流）。
- **原岛不重派**：拆分时留下的那部分接着用自己的源。家岛从开服起就在，它的源是开服时给的（单岛时就是现在的样子）。
- **单岛（精确 / 齐步模式、对拍）**：从不拆分，四个源和以前完全一样（实体种子源仍是 `ENTITY_RANDOM_SEED`），三套对拍不受影响。
- **验证**：`world/island_alone_tests.rs` 的「分开跑 = 一起跑」：三组在一个多岛世界里，对每组单独一个世界，比较窗口里放 `/loot spawn` 的物品、`/summon` 的牛（跑 `finalizeSpawn`）、刷怪蛋的牛，跑 260 刻（牛随机游走、寻路，走出 8–10 格），中途再并拆一次、之后再生成一波；逐刻比每组的内容指纹、实体的完整状态（含网络 ID 和自己的随机源）、这一组的岛的随机源和每名玩家收到的全部字节，全部相同。两边建岛的全局游戏时间和下一个实体号在测试里断言相等（实体号：单独那份在别的组生成实体的那一刻领同样多的空号）。改坏确认：新岛种子源掺进原岛种子源的状态、并拆时整条丢掉一头牛的跟踪状态，都被抓到。
- **已知差异（设计内）**：多岛下新生成实体的种子、新岛的 `Level.random` / 音效种子 / 战利品序列都和整个世界一个岛时不同，所以取随机数的新实体不能做「多岛 = 单岛」的逐字节对照；那条对照（`world/island_runtime_tests.rs` 的含新实体测试）只放不取随机数的下落方块。差异写进总设计稿第 13 节的多岛条目。

---

## 4. 跨岛

### 4.1 离境和到达

总设计稿 6.5 的推导成立：带票的东西不会走出岛（玩家走近别的岛之前两边已经合并：两岛已加载区块之间至少隔 8 个区块，鞘翅 33 格/秒也要 4 秒才能跨过，合并只要等一刻）；不带票的东西走不出已加载范围。所以要处理的只有：

| 情况 | 流程 |
|---|---|
| 进服 | 主控收到 `Join` → 挂出生点的玩家票 → 分区器当场给出目标岛（可能是新建的空岛）→ 玩家作为到达对象进那个岛的信箱 → 岛下一刻开头放进世界、发进服序列。和现在一样不等区块交付 |
| 离开 | `Leave` 进玩家自己的入站队列 → 岛移除玩家、编码玩家数据，作为效果交回 → 主控更新 Tab 列表、交给 IO 写盘、撤票 |
| `/tp` 到别的岛（含 `/tp A B`） | 源岛把玩家整个拿出来（`Player`、`links` 里他的 sink、菜单、讲台视图、追踪状态）作为 `Depart { 玩家, 目的地 }` 交回；主控按目的地挂票、问分区器要目标岛（可能新建），放进它的信箱。和进服一样不等区块 |
| `/tp` 到同一岛内 | 照现在的 `move_player`，不经过主控 |
| 掉出已加载范围的普通实体 | 现在的三种实体速度都很小，实体只在 5×5 都已交付的区块里 tick，正常走不出去。**现状没有核对过实体移进未加载区块时 Bamboo 怎么处理**（第 7 节第 5 条）。第一版断言不发生，发生了就按 6.5 交给主控随区块存盘 |
| 跨岛的命令 | 4.4 |
| 全局效果 | 主控生成帧，经信箱发给各岛的玩家（第 2 节第 2 条） |

### 4.2 玩家视野跨两个岛时的发包

`[推导]` **不会发生。** 一名玩家能收到的区块都满足「在他的视距内、已经交付」。视距内的方形区域全部被他自己的加载票覆盖（视距 ≤ 加载半径），方形是连通的，含他所在的区块；这些区块被分区器按 3.1 归进同一个岛（中间没生成好的区块也算，因为划分用的是票想要的集合）。所以：

- **实体追踪**（`entity_tracking.rs` 的可见条件是「在实体追踪距离和视距里、且区块已发给这名玩家」）、**玩家互相可见**（`entity_sync.rs`）、**方块变化广播**（`chunk_broadcast.rs` 按 `player.chunks.is_chunk_tracked` 过滤）、**区块发送**（`chunk_tracking.rs` 只从本岛的 `ChunkStore` 取）都只涉及本岛，代码不用改。
- 唯一的例外是拆合和离境的那一刻，此时岛是停放的，没有发包。
- 调试构建断言「玩家追踪的每个区块都在他所在的岛里」。

如果以后加了比视距更远的追踪（例如末影龙、全局音效），按「全局效果」处理。

### 4.3 「跨岛对玩家无感」具体指什么

| 可观察的东西 | 怎么保证 | 残留差别 |
|---|---|---|
| 看到的方块、实体、别的玩家 | 4.2：视野不跨岛 | 无 |
| 走近另一群人时的卡顿 | 3.1：按票的集合提前合并；合并 < 5 ms | 合并那一刻两岛都多花几毫秒（要量） |
| 区块到达的速度 | Director 不变；交付经信箱 | 性能模式下交付晚一刻（≤ 50 ms），不再在同一刻的收包阶段就插进来 |
| 昼夜、天气 | 主控 20 TPS 推进，同一份帧发给所有岛 | 各岛的玩家收到 `SetTime` 的刻可以差 1 刻 |
| Tab 列表、进出服消息、延迟 | 主控扇出 | 跨岛的人晚 ≤ 1 刻 |
| 聊天 | 主控扇出，各岛打包 | 跨岛晚 ≤ 1 刻；不同岛的两条几乎同时的消息，在不同岛的接收者那里先后可以不同 |
| 定位栏（`ServerWaypointManager`） | 岛每刻把本岛玩家作为发射方的状态报给主控，主控并进 `Global` 上的发射方表随快照下发；接收方的连接跟着玩家，只读这张表（`waypoints.rs`） | 发射方的变化不论同岛异岛都晚 1 刻到（同岛也读表，多岛和单岛逐字节相同）；接收方自己动了当刻重算 |
| 跨岛传送 | 离境 / 到达 | 晚 1 刻，和现在传送到没加载的地方要等区块一样 |
| 全局命令（`/time`、`/weather`、`/gamerule` …）的效果和反馈 | 主控执行 | 发令的人在岛里，反馈晚 ≤ 2 刻 |
| 一个岛卡顿 | 各岛各自的截止时间 | 卡的岛里机器整体变慢，别的岛不受影响（这是目的） |
| 机器的相对时序 | 岛内齐步走，拆合时平移时钟 | 无 |
| 玩家的出站缓冲（第 7 步定） | 只有玩家所在的岛写他的缓冲。只有一个岛时主控只在岛停放的时候写（分离驱动一刻的第 ① ③ 段），岛在 tick 线程上跑时不碰，刷出在岛交回之后，主控这一刻的帧和岛的帧同一次交给连接层；多岛时主控的帧投进各岛的出站信箱（`links.rs` 的 `FrameMail`），岛下一刻写进去 | 单岛：岛里算出的计分板准则和延迟广播排到这一刻岛写的包后面（同一刻）；多岛：晚 ≤ 1 刻 |

### 4.4 命令分三类

`command/catalog.rs` 原表是 51 个顶层字面量（含 `tp`、`tell`、`w` 这类别名）；生物第二段接入 `/summon` 后是 52 个，`/summon` 只动本岛的实体表，归本岛类。

| 类 | 命令 | 多岛时 |
|---|---|---|
| 只动本岛 | `setblock`、`fill`、`clone`、`particle`、`playsound`、`enchant`、`clear` / `give` / `gamemode` / `stopsound` / `spawnpoint` / `title` / `tellraw` / `kick` / `transfer`（目标都在本岛时） | 当场执行，同现在 |
| 只动全局 | `time`、`weather`、`gamerule`、`difficulty`、`worldborder`、`seed`、`setworldspawn`、`defaultgamemode`、`op` / `deop` / `ban` / `ban-ip` / `banlist` / `pardon` / `pardon-ip` / `whitelist`、`save-all` / `save-on` / `save-off`、`stop`、`setidletimeout`、`version`、`help`、`list`、`scoreboard`、`team`、`bossbar`、`loot`、`random`（第 10 步改：按名随机序列全世界一份、挪到主控，见 3.3「岛的随机源」第 2 条） | 岛把（来源、命令行）作为效果交回，主控执行，反馈和帧经信箱回来 |
| 可能跨岛 | 带 `@a` / `@p` / 玩家名的 `tp`、`give`、`clear`、`gamemode`、`kick`、`title`、`tellraw`、`msg` / `tell` / `w`、`me`、`say` | 选择器先在本岛解析；有本岛以外的目标时交给主控按岛拆成子命令下发，各岛下一刻执行并回报，主控汇总反馈（6.6「最多晚两刻」） |

（2026-11-18 补）上表是按「在哪执行、怎么排队」分的；多岛时主控执行一条命令要把多大的世界借到一起，另按 4.5 的范围表（`World` / `Players`）定：`setblock`、`fill`、`clone`、`summon`、`loot`、`gamemode`、`defaultgamemode` 要整个世界。

只有一个岛时（第 1–7 步、精确模式）三类都当场执行，和现在逐位相同。

### 4.5 命令看到的世界（第 10 步 c 段的前提二，2026-11-18）

**问题**：玩家命令和控制台命令在发起人所在的岛（控制台在家岛）上执行，`on_master` 只把别的岛上的**玩家**借过来。命令里的方块坐标落在别的岛时报 `argument.pos.unloaded`；`/gamemode` 读目标玩家脚下的方块（`near_ground`），目标在别的岛时读到的是「没加载」，悄悄给出和单岛不同的飞行状态；`/fill`、`/clone` 的范围跨两个岛时只有一部分成立。

**现状核对（按代码）**：52 个顶层命令里没有 `/execute`、`/kill`、`/data`，选择器 `@e` 现在只返回玩家（`command/select.rs`，Bamboo 的非玩家实体还不能被命令选中）。所以「别的岛上的非玩家实体被 `@e` 漏掉」现在不会发生（单岛也选不到），要解决的是方块、方块实体、容器、命令生成的实体（`/summon`、`/loot spawn`）和读方块的玩家命令。以后给选择器接上非玩家实体、加 `/execute` 这几条时，下面的做法不用改：它们拿到的就是一整个世界。

**做法：全部岛临时拼成一个 `Region`，命令在它上面执行，执行完按原样拆回去。** 任务书的 (a)「拼起来的视图」如果做成按区块路由的访问层，要把 52 个命令和它们用到的方块逻辑（`Region::block_level` → `World`，一次 `setblock` 会碰区块表、计划刻、方块实体、红石记忆、容器、待广播的变化等十几张表）全部改成经过路由，每一处漏改就是一条「悄悄只作用于一部分」；(b) 按岛拆子命令做不了跨岛的 `/clone` 和跨边界的 `/fill`。第 9 步已经有整批的 `absorb_island` / `split_off_island`，并且证明过「拆了合回来逐位相同」，所以这里用第三条路：

1. **拼**（`Islands::unify(into)`，主控线程，全部岛停放）：除 `into`（发起人所在的岛，控制台是家岛）以外的每个岛，记下它的区块集合、玩家集合、四个随机源的**状态**、剖析器、和 `into` 的时钟差，把它的 `Region` 整个并进 `into`（时钟不同时按 5.1 平移）。岛这一层的东西（区块信箱、存盘名单和报告、排队的全局改动、回执、欠刻）不动，留在各自的槽位里。
2. **做**：命令在拼好的 `Region` 上执行，和整个世界一个岛时走的是同一段代码、看到的是同样的表。
3. **拆**（`Islands::divide`）：按记下的区块集合和玩家集合把每个岛的 `Region` 拆回去，换回它自己的随机源状态和剖析器，时钟平移回去。

宿主、Director、分区器、邮筒在这期间不知道有这回事（闭包只拿到 `(&mut Global, &mut Region)`），不用改记归属。

**任务书问的几件事**：

| 问题 | 回答 |
|---|---|
| 命令中途的副作用落到哪个岛 | 都先落在拼好的 `Region` 里。拆的时候按位置的（方块、计划刻、方块事件、方块实体、容器、红石记忆、待广播的方块 / 光照变化、新生成的实体、存盘标记）跟着区块回到拥有那个区块的岛；按玩家的（出站缓冲里已经写好的包、菜单、玩家身上的状态）跟着玩家回到他原来的岛。音效、粒子、反馈在执行时就写进了各名玩家自己的缓冲，先后和单岛相同 |
| 取随机数用谁的 | `into` 的（发起人所在的岛；控制台是家岛）。所以玩家在自己岛上发的命令取数和以前一样（「分开跑 = 一起跑」不变）；作用到别的岛的命令取的也是发起人岛的随机源。被并进来的岛的四个随机源状态原样存着、拆回去时换上，不会被别的岛的命令推进 |
| 命令让玩家跨了岛 | 玩家拆回他**原来**的岛，站在别的岛的区块上，之后照旧由 `relocate_players` 等原岛把他的视野清干净再搬（4.1，和以前借玩家时一样）。例外：几个岛的玩家被放上同一棵骑乘树时，拆之前当场清场，全部归到载具所在区块的岛（`keep_riders_together`）；同乘的人之后跨岛也一起搬 |
| 命令让实体到了别的岛的位置 | 实体按所在区块拆，直接进拥有那个区块的岛（不再经过 `move_stray_entities`）。哪个岛都没加载的位置上的实体留在 `into`，和以前一样 |
| 拆不回去怎么办 | 拆的前提是 tick 边界、各表不在 tick 中途。命令在收包阶段执行，本来就满足；不满足时 panic（和 `move_player`、`absorb_island` 现有的断言一样），不会带着拼错的世界继续跑 |

**光照**：以前拆合要求光照全部算完（`finish_light_updates`）。命令改方块只是把光照任务排进队列，等这一刻的光照阶段算；如果拆之前当场算完，同一刻里先后两条命令（先放再拆同一处光源）在多岛世界里会各算一轮、多标一批「变过的段」，单岛只算一轮——字节就不同了。所以这一步让光照的**任务队列也能跟着区块拆合**（`light/queue.rs` 的 `split_off` / `absorb`：排好的轮次、正在攒的一轮、留着的区块副本都按区块分，轮次的个数和先后不变），拆合的前提从「光照全部算完」放宽成「没有算到一半的轮次」。拼之前某个岛正好有算到一半的轮次（上一刻的光照超过了每刻 8 万步的预算）时仍然先把它算完；这种情况下多岛的光照本来就比单岛早到（每个岛各有一份预算），不是新的差异。运行时的拆合（`settle_islands`）照旧先算完，行为不变。

**哪些命令要拼**（`command/class.rs` 的 `SCOPES`，测试核对 52 个顶层字面量一个不漏）：

| 范围 | 命令 | 做法 |
|---|---|---|
| 整个世界 `World` | `setblock`、`fill`、`clone`、`summon`、`loot`、`gamemode`、`defaultgamemode` | 拼 → 做 → 拆 |
| 只碰玩家和全局状态 `Players` | 其余 45 个 | 照旧只借玩家（逐个文件核过：只读写 `players` / `links` / `global` / 管理名单 / 发起人岛的随机源，见下） |

`Players` 这一栏是按代码核的：`command/*.rs` 里只有 `blocks.rs`、`clone.rs`、`summon.rs`、`loot.rs` 用 `block_level`、`containers`、`entities`、`block_items`、`command_blocks`，`players.rs` 的 `apply_mode`（`/gamemode`、`/defaultgamemode` 和改模式包）读 `chunks`。改模式包只改发起人自己，他在自己的岛上，不用拼。新加的命令不在表里时测试失败；拿不准的归 `World`。范围只看第一个词，所以另加一道：发起人的权限等级不够用这个顶层字面量时（解析一定失败、只发一条和方块无关的反馈）不拼，只借玩家（`command::borrow_for`），没有权限的玩家打 `/setblock` 不能让全服顿一下。有权限、但后面写错了的命令照样拼一次（只有 OP 能触发）。

**为什么不是每条命令都拼**：拼和拆各扫一遍全部岛的表（第 9 步微基准：1000 个区块合 1.7–1.9 ms、拆 3.7–4.2 ms），`/msg`、`/me`、`/list` 是没有权限的玩家也能发的，每条都拼等于让任何人随手让全服顿一下。

**混合驱动**：命令本来就等全部岛停放（5.5.2）才做，拼的时候没有不在主控手里的岛；被判死的岛已经不在表里（5.6）。各岛时钟不同时并进来按时钟差平移、拆回去再平移回来，两次相抵。

**代价和已知差异**：

- 每条 `World` 范围的命令付一次全部岛的合并和拆分；被并进来的岛的红石缓存、区块包缓存、单元划分统计清空（不能留：拼着的时候它们收不到失效通知）。只损失命中，行为不变。把「只涉及一两个岛」的命令识别出来只拼那几个岛留到以后。
- 命令方块现在不执行命令（`command_block.rs` 只有放置、打开和保存），所以没有「命令方块里的命令只看得见本岛」的问题。以后接上执行时不能在岛自己的一刻里直接跑：要么交给主控按这张范围表执行，要么明确限制在本岛并报错。
- 取随机数的命令（`/summon` 的牛、不带序列的 `/random`、`/playsound` 的种子、`/weather` 的时长）用发起人岛的随机源，和单岛世界的数不同（3.3「岛的随机源」已有的差异）。

#### 4.5 的实现和测试（2026-11-18）

代码：`island.rs`（`Islands::unify` / `divide`、`IslandShell`、`Borrow::World`）、`world.rs`（`on_master` 的整个世界分支、玩家命令按范围借）、`world/island_hybrid.rs`（控制台命令按范围借）、`command/class.rs`（`CommandScope`、`SCOPES`、`scope_of`）、`region/island_split.rs`（`IslandIdentity`、`absorb_island_keeping` / `split_off_island_restoring`，拆合的前提改用 `ready_to_split_island`）、`mc-bamboo-world` 的 `light/queue.rs`（光照任务队列的 `split_off` / `absorb`）、`light/mod.rs`、`store.rs`（`ready_to_split`）、`mc-bamboo-blocks` 的 `entity/store.rs`（实体种子源的存取）。没有 `unsafe`。

顺带修的一处：`interaction/level.rs` 的 `write_block` 原来对没加载的位置也打待存标记、叫醒关注者（写不进去，标记取走时按「已加载」滤掉，是无效的）。`/fill` 的范围穿过没加载的区块时这些标记留在发起人的岛上、不属于任何岛的区块，拆岛时没处放，改成没加载的位置直接返回。单岛下只少了这些无效标记。

| 要求 | 测试 | 改坏确认 |
|---|---|---|
| 多岛 = 单岛，逐字节（每组内容指纹、岛时钟、每名玩家收到的全部字节，每刻比；多岛那份每刻另查「每个岛上的每一类东西都属于它」和 6.2 第 3 条的不变量） | `commands_reaching_other_islands_match_one_island`：两个种子（挑有一对组在同一条轴线上的），19 步、30 刻。`/setblock` 到别的岛（玩家发）；同一刻里两个岛上的玩家先后放、拆同一处光源；别的岛上放箱子、`/loot insert` 往里装；`/clone` 源在岛 1、目标在岛 2、发起人在岛 0；再由岛 1 上的人 `clone … replace move` 从岛 2 搬到岛 0（带箱子里的东西，三个岛各不相同）；`/fill` 两头各在一个岛上、中间穿过没加载的区块；`/loot spawn` 和 `/summon minecraft:cow` 到别的岛；`/tp` 以后 `/gamemode`（`@a` 和点名）、控制台 `/defaultgamemode`、控制台 `/gamemode`（读别的岛上玩家脚下的方块）；哪个岛都没加载的位置（两边报同样的错）；别的岛上 `fill … hollow`；`/loot replace block`；换一个发起人再改同一处；控制台发的 `/setblock`（见下「控制台」）。收尾断言跨岛的 fill 两头都填上了、牛在岛 1、掉落物在岛 2、搬到岛 0 的箱子带着东西、要整个世界的命令都拼过 | `seeing_only_the_senders_island_is_caught`：把「整个世界」退回只借玩家，同一个种子在第一条跨岛命令那一刻（第 1 刻）就失败 |
| 取随机数用发起人岛的、别的岛的不被推进 | 同一条测试每刻断言：发起人以外的岛的 `Level.random`、音效种子源、实体种子源的状态前后相同。取实体种子的命令都由同一个发起人发，他的岛和对照那一个岛对齐成同样的状态，所以生成的牛和掉落物逐字节相同 | — |
| 只碰玩家的命令不拼；拼完每个岛还是原来那个 | `joining_for_a_command_leaves_every_island_as_it_was`：`/msg`、`/list`、`/clear`、`/time` 之后拼的次数是 0（`/give` 要在目标玩家的世界里扔物品、放音效，见 `giving_borrows_the_target_players_island`）；改别的岛上一格的两条 `/setblock` 之后仍是 0（4.5.1 第 11 节，以前是 2），从一个岛到另一个岛的 `/clone` 和说不清范围的 `/waypoint list` 各拼一次。每一步之后每个岛的编号、区块、玩家、四个随机源的状态、信箱里的位置都和之前相同 | — |
| 52 个顶层字面量都定了范围 | `command::class::tests::every_root_literal_is_classified_and_registers_matching_actions`（范围表和注册的顶层字面量逐个对上）、`the_scope_of_a_line_follows_its_first_word` | — |
| 光照任务跟着区块拆合 | `mc-bamboo-world` 的 `queued_light_tasks_travel_with_their_chunks`（不到一轮、超过一轮两种：改完不算就拆、各自算，结果和「变过的段」与不拆直接算相同；两边各自排着任务并起来再算也相同）、`an_island_split_waits_for_a_running_light_round` | 拆分时丢掉排着的任务：失败在「两边都还有没算的光照」 |
| 混合驱动「都按时 = 齐步」 | `hybrid_with_every_island_on_time_matches_lockstep` 的脚本里加了 `/setblock` 到别的岛、别的岛上的 `/fill`、跨岛 `/clone`、`/gamemode adventure @a`、控制台 `/gamemode`，以及（第 10 步 c 段前提复查时补）`/summon` 牛到别的岛、`/loot spawn` 到别的岛、控制台 `/gamemode survival @a`；收尾断言牛和掉落物真的落在了对应的岛上 | 原有的 `the_on_time_comparison_catches_a_broken_borrow` |
| 没有权限用这条命令的玩家不拼 | `command::class::tests::a_command_the_sender_may_not_use_borrows_only_players`；`joining_for_a_command_leaves_every_island_as_it_was` 里权限等级 0 的玩家发 `/setblock` 以后拼的次数仍是 0 | — |

**控制台**：Bamboo 的控制台来源没有位置，`/setblock`、`/fill`、`/clone`、`/summon`、`/loot` 从控制台发现在报 `permissions.requires.player`（和岛无关，单岛也一样；官方控制台可以用绝对坐标）。所以控制台发起的同类命令里真正执行到的只有 `/gamemode` 和 `/defaultgamemode`；方块类的那几条在对照里验证的是「两边报同样的错」。给控制台补上绝对坐标是命令系统的事，不在这一轮。

**拼和拆的代价（量级，没有另做测量）**：第 9 步的微基准是 1000 个区块合 1.7–1.9 ms、拆 3.7–4.2 ms。拼是每个别的岛并一次，总量和全部已加载区块数成正比；拆是从拼好的 `Region` 里一个一个岛拆出去，按区块分的表只动被拆走的那部分，但有几张表（实体主表、方块实体、计划刻等）每拆一个岛都要扫一遍剩下的全部，岛多时最坏是「岛数 × 区块数」。所以一条 `World` 范围的命令大约是每 1000 个已加载区块 6 ms 起，几万个区块、十几个岛时可以到一两百毫秒，也就是让全服顿几刻。只有 7 个顶层命令（`setblock`、`fill`、`clone`、`summon`、`loot`、`gamemode`、`defaultgamemode`）这样做，而且都要权限等级 2 以上；别的 45 个只借玩家，和以前一样。

**没有的命令**：`/kill`、`/execute`、`/data` 和能选中非玩家实体的 `@e` 现在都不存在（见本节开头），任务书里点名的 `/kill @e`、带 `sort=nearest,limit=` 的 `@e`、`/tp @e`、`/execute as @e at @s run …`、`/execute if block`、`/data get block|entity` 没法测，也没有「悄悄只作用于一部分」的问题（单岛同样选不到）。选择器只选玩家的部分（`@a`、`@p`、带排序和数量上限）照旧借全部玩家，由原有的 `cross_island_commands_and_chat_match_one_island` 覆盖。

**第 12 步之后的状态**：拼 / 拆的代价已经压到「只和搬动的内容成正比」（18.2），但 4.5 的范围语义没改：一次 `World` 命令仍要把**全部**岛的 `Region` 搬两遍，4 岛 × 4900 dense 上界 ≈ 69 ms。后来先改成按需借，再改成谁也不先拼，见 4.5.1（现状在它的第 11 节）。

#### 4.5.1 命令按需借岛（2026-11-19，设计已审）

> **现状看第 11 节。** 第 1–5 节和第 10 节写的是「执行前先算出要借哪几个岛、拼起来」的规划器，2026-12-23 换成了「岛坐着不拼，命令走过去」，规划器的代码已经删掉。那几节里命令会碰到哪些东西的分析、第 1 节的性质 2 和 3、第 6 节没加载的地方怎么算、第 7 节的双跑对照仍然成立。

**目标**：一条命令真正涉及几个岛，就只把那几个岛的 `Region` 拼起来；能不拼就不拼。范围语义不变——命令在所涉及的那片世界上看到的东西，必须和现在「全部岛拼成一个」逐字节相同。齐步（`island_threads = 0`）与显式精确模式的结果不变，对照测试、不变量断言、全量对照、拆合「不改内容」一条不删、不放宽。

##### 1. 一个集合 `R`，三条必须成立的性质

**`R` = 这条命令（包括它的所有可能分叉）可能读、写、创建、搬动的任何东西所在的岛的集合**，恒含发起人的岛 `into`。规划器只算这个集合；`R` 里的岛并进 `into`，`R` 外的岛**只把玩家那几类表借过来**（`gather`）。这样一条命令看到的 `Region` 是「全拼的 `Region` 去掉 `R` 外岛的方块/容器/实体表」，而 `region.players`、`links`、`player_grid` 仍然是全集。

要证明按需借和全拼逐字节相同，只需三条性质：

1. **`R` 是闭包**：命令执行期间碰到的每个位置、每个实体、每个玩家，若在 `R` 外的岛上有对应内容，那条内容一定不被观察。`R` 由 3（选择器）和 4（逐条命令）算出，取保守超集；算不出来就全拼兜底（5）。
2. **玩家全集**：`feedback::success` 给 `region.players` 里每个 OP 发 `chat.type.admin`（还经 `links.fan_out` 给不在场岛上的 OP）；`interaction::send_effects` 的音效按 `region.players` 全扫、等级事件按 `player_grid.near(…, 64)` 找附近的人——岛之间至少隔 3 个区块，但 64 格的半径能越过这个间隔，所以**不是 OP、也不在任何选择器里的玩家也必须看得见**。故 `R` 外的岛一律 `gather` 借玩家，不按命令种类精简。
3. **随机数归发起人**：取随机数仍用 `into` 的四个随机源；借进来的岛的随机源状态 `divide` 时原样换回，别的岛的随机源/实体种子源不被推进（4.5 已有逐刻断言）。

**为什么不单独借实体表**：`select::find_with_source` 按「玩家 ID 升序、非玩家 uid 升序」遍历，`EntityStore::absorb` 用 uid 有序的 `BTreeMap`，所以只并一部分岛时实体表仍是全局 uid 升序——但**少了 `R` 外岛的实体**。若某个实体恰好是选择器候选，`@e` 的结果、`sort=random` 洗牌的 `nextInt` 次数、`@e[limit=1,sort=arbitrary]` 的提前收手位置全都会变。因此凡是选择器可能命中非玩家实体的命令，把那些实体所在的岛**整个并进 `R`**，而不是只搬实体表。这样不新增任何拆合代码，也不用处理「实体在执行期间换了位置、该归谁」的问题。代价是这类命令会借多个岛，但仍严格不超过全拼；用户的头号场景 `tp <玩家> <坐标>` 完全不读实体表，`R = {into}`。

**防「静默少看一部分」**：`R` 是超集才安全，规划器绝不能因为漏算而悄悄改变结果。规划器对任何「算不出来 / 参数不认识 / 筛查读不到某个岛」的形态一律全拼兜底（5）；`#[cfg(test)]` 的等价性对照每次命令执行后另起一份「强制全拼」的结果逐字节比（7），改坏确认 ①（故意漏借一个岛）就是验这个对照真的能抓到。正式构建里不加运行时全表扫描，代价要真的降下来。

##### 2. 借什么、怎么还（复用第 12 步的记名单）

`Borrow` 加一个变体 `Islands(BTreeSet<RegionId>)`（`World` 保留作全拼兜底，等于 `Islands(全部岛)`）。`World::on_master` 的 `Islands` 分支执行顺序：

1. **先算 `away` / `absent`**（`away_ids()` / `away_players()`），因为接下来 `lift` 会让借进来的岛的槽位看起来「不在主控手里」；`begin_fan_out(absent)` 仍按这一份名单开。命令本来就等全部岛停放（5.5.2），正常路径上它是空的。
2. **`Islands::unify_subset(into, R)`**：和现有 `unify` 用同一段 `lift` → `IslandShell` → `absorb_island_keeping`，只是 `others` 从「全部别的岛」换成 `R \ {into}`；`UnifiedIsland` 的记名单（区块、玩家、四个随机源状态、剖析器、时钟差）一字不改。`R = {into}` 时整个跳过，拼/拆次数 0。
3. **`gather(into, Borrow::All)`**：借玩家。`parked_ids()` 天然跳过第 2 步 lift 过的槽位，所以只借 `R` 外的岛，不用改 `gather`。
4. **执行**：`work(&mut global, region)` 拿到的是「`R` 的方块/实体 + 全部玩家」。
5. **还原**：`end_fan_out` → `divide(into, unified)`（按记名单原样拆回借过的岛）→ `scatter`（把借来的玩家还回去，时钟平移回来）→ `publish_global` → `post_fan_out`。`publish_global` 在 `divide` / `scatter` **之后**做（现在的 `Borrow::World` 分支也是这个次序），这样借进来的岛、只借了玩家的岛都拿到同一份全局快照。**不做 `move_stray_entities`**：全拼的 `Borrow::World` 分支也不做（`divide` 按位置把实体分回各岛，哪个岛都没加载的实体留在 `into`），按需借走同一条 `divide` 路径，结果自然相同；多做一次会多搬一次、字节不同。

`Borrow::All`（`Players` 类命令）的路径一行不动。`Borrow::World`（兜底）仍走现在的 3 行拼/做/拆、不 `gather`。三条路径的 `island_unify` / `island_divide` / `island_world_command` 计时保持一致，另外记 `island_borrowed_islands` = 借了几个岛（兜底 = 全部）。

**只 lift 一部分岛的实现细节**：

- `IslandSlot::lift()` 不记 `away_players`：借用期间被 lift 的槽位 `away_players` 为空、`holds_player` 查不到他们，但**所有玩家此刻都在 `into` 的 `Region` 里**，`island_of_player` / `player_ids` 会从 `into` 这个槽位回答，和全拼时一致。**唯一要改的是取名单的时机**：`away_ids()` / `away_players()` 必须在 `lift` **之前**算好（上面第 1 步），否则 `away_ids()` 会把借进来的岛误当成「不在主控手里」，给它们多投一份 fan-out 帧。`post_fan_out` 也用这同一份提前取好的名单。
- `assert_gap` 仍然成立：`absorb_island_keeping` 的 `assert_gap(other.loaded, |_| false, mine.is_loaded)` 和 `split_off_island` 的 `assert_gap` 只要求「借走的已加载区块」与「留下的已加载区块」切比雪夫距离 ≥ `ISLAND_GAP`(=3)。`R` 外岛的区块根本没并进 `into`（只借了玩家），所以 `into` 里留下的就是 `into` 自己 + 已并进来的 `R` 岛；岛的划分本来就保证任意两岛之间 ≥3 个区块，`R` 是任意子集都成立。`player_grid` / `entity_tracking` 的「视野和配对不跨切口」前提也成立：所有玩家都在 `into` 上，没有哪名玩家被留在 `R` 外的岛上。
- **插入次序**：`links` / `players` / `entity_tracking` / `entities` 都是按 ID 或 uid 排序的表，插入次序不影响内容和遍历顺序；唯一按插入次序的是 `PlayerGrid::absorb` 往 `cells` 的 `Vec` 里 push，而 `send_level_event` 用 `player_grid.near()` 只是给每个附近的玩家各写一遍**同一份帧**（`debug_assert` 也只比数量），所以每名玩家收到的字节与插入次序无关。等价性测试逐字节比 `take_frames()` 兜底。
- **兜底 = 全部岛**：`Borrow::World` 的实现保持原样（`unify` 全部 + 不 `gather`），这样兜底路径和改前逐位一致，压测里能直接和改前基线比。

**`Borrow` 的计算入口**：`command::borrow_for` 现在拿 `(line, level)`；改成 `command::plan_borrow(&Islands, into, source_id, line) -> Borrow`，在 `world.rs::on_request`（玩家）和 `world/island_hybrid.rs`（控制台）里、调用 `with_players` / `on_master` **之前**调用。规划只读：用 `commands().graph.parse(line, level)` 得到和执行时同一个 `ParsedCommand`（`graph.parse` 是纯函数，不取随机数、不改状态），按 3/4 折算 `R`；`may_use_root` 权限门保留（不够权限 → `Borrow::All`，和现在一样不拼）。解析失败也归 `Borrow::All`：现在「有权限但写错了」会白拼一次，改成不拼没有可观察差别。控制台的 `source::of` 用 `into` 的出生点快照，和控制台命令现有的坐标解析一致。

##### 3. 选择器 `@e` / `@n` / `@r` 等：逐岛只读找候选岛

主控处理命令时全部岛停放（5.5.2），可以直接读。用户的做法是「逐岛只读找出匹配的实体，只借命中的岛」，这里「匹配」= **过全部过滤条件的候选**（不是排序/`limit` 之后的最终结果）：`sort=nearest` / `furthest` / `random` 要先看到全部候选才知道谁命中，所以借的必须是「至少有一个候选的岛」，而不是「最终选中者所在的岛」。

给 `select.rs` 加一个**只读的候选筛查**：和执行期 `find_with_source` **共用同一份 `matches` 过滤**（`distance` / `dx,dy,dz` / `type` / `name` / `tag` / `game_mode` / `rotation` / `scores` / `team`，`board` 传 `None`，与 `targets` / `players` / `one_target` 一致）、共用 `volume_box` 和 `selector.position(source.position)` 的基准点，逐岛列出过滤后的**全部候选**（玩家和非玩家实体，`select::candidates`），非玩家候选所在的岛加入 `R`；玩家候选本身不产生岛（玩家全借），但命令要在玩家的位置读写方块时（`gamemode` 的脚下、`kill` / `damage` 的死亡掉落、`/execute at` 之后的相对坐标），按**候选玩家此刻的位置**算盒（第二轮，见第 4、5 节）。筛查**不排序、不截断、不调用 `shuffle`**（`sort=random` 用进程级 `JavaRandom`，规划期绝不能推进它）、不受 `limit` 影响；`@s`、玩家名、UUID 三种短路形式和执行期一样不再过其余过滤，各岛只读找命中者。`@s` 和 `distance` 的基准都取**这一步的执行上下文**（`/execute` 的分叉），不是发起人。

这样执行期 `select::find` 看到的候选表 = 全部玩家（借来的）+ 全部有候选的岛的非玩家实体（并进来的），按全局 ID 升序，和全拼**完全同一个集合**（没候选的岛本来就不会贡献候选）。于是：

- `Arbitrary` + `limit` 的提前收手、`Nearest` / `Furthest` 的 `distance_key` 稳定排序、`Random` 的 `shuffle` 取数次数与顺序——都与全拼逐位相同；
- `@p` / `@a` / `@r` 只选玩家，一个岛都不用并；
- `distance` / `dx,dy,dz` 的基准点按 `source::of(into.region, id)`（或 `/execute` 模拟出来的来源）算，与执行期同一份来源；
- 排序、`limit`、`sort=nearest` 全部仍由执行期的 `sort_and_limit` 决定，规划期不重算。

**筛查漏一个岛**（把「有候选」误判成无候选）会让候选集、洗牌序列、`@e[limit=1]` 的结果全变，改坏确认里专门有一条；筛查读不到某个岛（混合驱动下岛不在主控手里）或参数不认识时整条退回全拼兜底，不猜。`/summon` 的 `has_mob_uuid` 是**全表扫描**，不属于选择器，按第 4 节的专门规则（只按显式 UUID 借撞车的那个岛）处理。

##### 4. 逐条命令的岛集合

下表的「发起人岛」恒在 `R` 里（相对坐标 `~` / `^` 按发起人位置/朝向解，反馈和效果写进他的链路；控制台的发起人岛是家岛，坐标按出生点解）。

**方块盒与「邻格」**：`setblock` / `fill` / `clone` 的每格 6 邻格、`affect_neighbors_after_removal` 的邻格、比较器隔一格、`after_block_changed` 的形状更新链（`UPDATE_LIMIT=512` 层、`update_indirect_neighbour_shapes` 还会跳两格）都可能读写别处。取**整条命令的方块范围向外扩 32 格（2 个区块）**的保守盒，盒里每个已加载区块按 `island_of_chunk` 查归属，未加载的不产生岛（见 6）。

界为什么够：`ISLAND_GAP = 3` 是两岛**已加载区块**之间的切比雪夫距离至少 3，中间只隔 2 个未加载区块，也就是 **32 格**（不是 3 个未加载区块）。命令触发的即时方块逻辑，每一跳读写的位置离上一个被改动 / 被读的位置最多 2 格——6 邻格 1 格、`update_neighbour_for_output_signal` 的比较器隔 1 格、`update_indirect_neighbour_shapes` 与红石线斜向 2 格、`affect_neighbors_after_removal` 的邻格 1 格；`UPDATE_LIMIT=512` 说的是**层数**不是跨度，绊线钩、铁轨、活塞、传送门框这类长距离逻辑都沿连续方块走，碰到非匹配方块就停。未加载的位置 `RegionLevel::write_block` 返回 false、`block_state` 读成 `VOID_AIR`，链式更新到那里读到空气 / 写不进去就断了，不再往外传，所以没有哪条连锁能跳过 32 格的未加载带。外扩 2 个区块既盖住所有直接 / 间接更新，又碰不到别的岛。盒里的区块位置数超过上限（暂定 4096）时退回全拼兜底，避免一条超大 `/fill` 让规划本身变成全表扫描。`/clone` 的源盒和目标盒各扩一次；`strict` 变体不跑邻居更新，为规划简单一律取同样的盒。

对抗用例（等价性测试里必须有）：① 命令落在岛 A 已加载区域的边缘、紧贴间隔带；② `setblock` 落在间隔带里、离岛 B 的已加载区块只有 1 格（B 必须进 `R`）；③ 一条红石线或绊线一直铺到岛的边缘，在另一端触发。

| 命令 | `R` | 说明 |
|---|---|---|
| `tp` / `teleport` | **目标和目的地都是玩家或坐标时不拼（`R = {into}`）** | 执行只写玩家表 / 链路 / 网格（`teleport.rs::move_player`，和重生的 `place_player_at_respawn` 同一段）和纯数值的 `ensure_spawnable`；跨岛落点之后照旧由 `relocate_players` 搬，反馈发给借用来的全部 OP。目的地是坐标时**不为落点在别的岛而借那个岛**（玩家不按位置拆）。**含非玩家实体时**（`targets` / `destination` / `facingEntity` 里有 `@e` / UUID）按 3 把候选实体岛加入 `R`；并且**非玩家实体的坐标目的地**要把目的地所在盒的岛也加进来：`move_entity` 直接改实体位置，而 `divide` 是按实体当前所在区块分实体的，目的地岛不在 `R` 时这头牛会留在 `into`（全拼时会被分到目的地岛）。`facingLocation` 是纯坐标，不借。 |
| `setblock` / `fill` / `clone` | 发起人岛 + 受影响盒（含 `clone` 源与目标）里已加载区块所属的岛 | `setblock` 一个 `pos`；`fill` 的 `from..to`（`hollow` / `outline` / `destroy` 范围相同）；`clone` 的 `begin..end` 和 `destination..destination+span`。`clone` 的 `filtered` 谓词读源格状态，盖在同一盒里。 |
| `summon` | 发起人岛 + `pos`（缺省发起人位置）所在盒的岛 + **显式 UUID 撞车的那个岛** | `finalize_spawn` 读 `pos` 的群系、取发起人岛的随机源；生成物的 `entity_seed_source` 归发起人岛。`summon_cow` 末尾 `has_mob_uuid` 扫全表查重（`DuplicateUuid` 会让命令失败）：**NBT 显式给了 `UUID` 时**，规划期用同一套 `nbt::load_into` codec 只读解出这个 UUID，逐岛只读查有没有实体占用，有就把那个岛并进 `R`，失败和反馈与全拼逐位相同；**没给 UUID**（随机生成）时不为查重额外借岛——岛并行跑刻时各岛加实体本来就不跨岛查 UUID（刷怪蛋、掉落物等都只查本岛），随机 UUID 撞车不在「分开跑 = 一起跑」的等价性要求之内，这是 3.3「岛的随机源」已有的差异。这样 `/summon` 不会因为「全部有非玩家实体的岛 ≈ 全部岛」而退化成全拼。改坏确认加「规划期漏查显式 UUID」。 |
| `loot` | 发起人岛 + `sourcePos`（`mine` 源读方块 / 方块实体）、`targetPos`（`insert` / `replace block` 读写容器、`spawn` 生成物品实体）所在盒的岛 + 所有选择器候选实体岛 | `give` / `replace entity` 的 `players` / `entities` 选择器按 3 处理；`kill` / `fish` 源现在明确报错（`need_entity` 在求值前就返回），不借额外的岛。`Spawn` 生成的掉落物按位置归属，所以 `targetPos` 的岛必须在 `R`；`random_sequences` 在 `Global`，不借岛。 |
| `kill` / `damage` | 发起人岛 + 目标（`kill` 的 `targets`、`damage` 的 `target`）**每个候选**（含玩家）此刻位置的盒 + `by` / `from` 的非玩家候选所在的岛；无参 `kill` 取执行者的位置盒 | `hurt_mob` 在目标处读方块、掉物品；`hurt_player` 可能致死，`player_death::die` 在玩家的位置生成掉落物，`divide` 按位置把它分回去，所以**候选玩家也要算盒**（第二轮：以前取全部玩家和全部实体的位置）。`by` / `from` 只把第一个结果的 ID 和位置填进 `DamageSource`，不在那里读写方块，只需借非玩家候选的岛让它选得到；`at <location>` 是纯数值。`kill @s` = 自己的岛；`damage <别的岛的玩家> 1` = 2 个岛。 |
| `enchant` | 发起人岛 + 选择器筛查出的非玩家实体候选岛（见 3）；只选玩家时**不拼** | 只写目标玩家的物品栏和链路、发反馈；`select::targets` 可能选到非玩家实体（单目标失败反馈要 `entity_name` 读实体表）。目标玩家全借即可。 |
| `gamemode` | 发起人岛 + **候选目标玩家**脚下那格所在盒的岛 | `players::apply_mode` 的 `near_ground` 读 `chunks.block(player.position().below())`；`target` 按 3 只读求候选，只对候选玩家算盒（第二轮：以前取全部玩家）。不带目标时 `players::gamemode` 改的是发起人自己（在 `into`），`/execute as` 换过的执行者也保守地算一盒。`gamemode creative` = 自己的岛；`gamemode survival <别的岛的玩家>` = 2 个岛。 |
| `give` | 发起人岛 + **候选目标玩家**所在那格的盒的岛 | `GiveCommand.giveItem` 全放进去时在玩家身上扔一个 `makeFakeItem` 假物品、放 `entity.item.pickup`（取那个世界的声音种子），生存模式放不下的掉在玩家脚下：都落在玩家所在的世界。`targets` 按 3 只读求候选，只对候选玩家算盒（`borrow.rs::give`）。测试 `giving_borrows_the_target_players_island`。 |
| `effect give` / `effect clear` | 发起人岛 + `targets` 的**非玩家候选**所在的岛；目标全是玩家时**不拼** | 按 `command/effect.rs` 逐条核过：玩家走 `player_effects::give` / `clear`，只改这名玩家的效果表、血量上限（`refresh_limits`）、吸收值和元数据脏标记，`update_mob_effect` / `remove_mob_effect` 只发给他自己；`/effect give` 走 `addEffect`，瞬间效果不当场结算（下一刻 `tickEffects`），所以命令本身不会伤害、致死；非玩家走 `World::add_mob_effect` / `clear_mob_effects`，从实体表里取出放回，不读方块；反馈发给发起人和管理员。`clear` 不带目标时是发起人自己。`effect give @s speed` = 自己的岛；`effect give @e[type=cow] slowness` = 有牛的岛。 |
| `defaultgamemode` | **不拼**（`R = {into}`） | 现在 `FORCE_GAME_MODE = false`，只改 `Global.state.default_game_mode` + 反馈；以后常量打开时按全服玩家逐个 `apply_mode`，退化为 `gamemode @a` 的规则（把所有玩家的脚下盒都借进来）。 |
| `data` | 发起人岛 + 主目标与 `modify … from` 第二目标的 `block`（盒）/ `entity`（候选实体岛）/ `storage`（不借） | `storage` 在 `Global`；`entity` 的存档 codec 读写实体表（`data_source::read/write`），按 3 找候选；`block` 按盒。`string` / `compute` / provider 现在明确报错，不借额外的岛。 |
| `execute` | 见 5 | — |

##### 5. `/execute` 的确定集合与全拼兜底

`/execute` 的链尾命令在**执行期**才重新解析（`execute.rs::run_action`），链的每一步会改来源位置 / 朝向 / 执行者并可能分叉，静态规划拿不到「执行期最终的坐标」。但 `Context` 的演化只读 `Region`（`target_pose` 读玩家/实体位置、`selection` 按当前上下文过滤），不取随机数、不发反馈，所以可以按 `apply_step` 的语义**只读地模拟整条链**，对每个分叉、每一步收集 `R`：

- **能算出确定集合的形态**：链上每一步都是 `as` / `at` / `positioned` / `rotated` / `facing` / `align` / `anchored` / `in` / `if` / `unless` / `store`（及它们的参数层），链尾命令是第 4 节表里有规则的那些，且 `run_command` 能按链的权限等级 `graph.parse` 成功。模拟器按每层的 `ChainStep.arguments` 折算，分叉和执行期 `apply_step` 一一对应（第二轮）：`as` 对每个候选分出一个执行者，`at` / `positioned as` 对每个候选分出一个位置（候选此刻的位置，不再取全部玩家和实体），`positioned <pos>` / `align` 改分叉的位置；`facing` / `if|unless entity` 等只读选择器的非玩家候选岛并进来；`positioned` / `facing <pos>` / `if|unless block` 的坐标按**当前分叉的来源**解成盒；`store … block|entity|storage` 的目标在全部分叉跑完以后由 `apply_store` 按**位置 (0, 0, 0)、没有执行者的零上下文**解，规划器也按这个零上下文另算一遍盒和候选；`score` / `bossbar` 不借岛；局部坐标 `^` 遇到会换朝向的层（`at` / `rotated` / `facing`）时全拼兜底（规划器不模拟朝向）；链尾命令的 `ParsedCommand` 递归交给同一个规划器（链尾是 `Players` 类时不加方块岛）。所有分叉的岛集合取并集。
- **保留全拼兜底**：链尾是另一个 `/execute`、链尾解析失败或它自己就是无法规划的命令、链上出现模拟器不认识的分支（`predicate`、`if function`、`summon` 之类当前树里没有的层）、参数名/类型对不上、`if/unless` 的谓词依赖模拟器拿不到的执行期状态、`store` 的目标形状不认识、分叉数量超过上限（暂定 256）、或模拟器任何一步要读它没借到的东西。**一律走现有 `Borrow::World`（全部岛），语义与改前完全一致**；绝不允许「猜一个更小的集合」。
- 条件分支 `if/unless` 的**条件本身**要读方块/实体，即使条件为假、链尾没执行，也必须借那片岛（否则模拟器和执行期看到的方块不同会影响反馈和 `store`）；模拟器只读，不判断条件真假，两种分支都算进去。
- **链尾在每个分叉上依次执行，前一个分叉改过的世界会被后一个分叉的选择器 / 条件看到**（例如前一个分叉 `tp` 走了一头牛、后一个分叉 `@e` 就选得到它）。`R` 仍然是超集：新建的实体只会落在已经在 `R` 里的位置（`/summon` 的 `pos`、`/loot spawn` 的 `targetPos`、掉落物的位置都按第 4 节折算过）；被搬的实体本来就是前一个分叉的选择器候选，其目的地（`/tp` 的坐标）也已经按第 4 节加进 `R`；链尾递归规划时把每个分叉的来源都算了一遍并取并集。确定性用例和模糊测试里专门加「多分叉、链尾会改世界」这一类。
- **计数**：新增剖析指标 `island_world_command_fallbacks`（每兜底一次一条样本，单位 times）和 `island_borrowed_islands`（每次借的岛数，0 表示没拼；每类命令分开看），进 `docs/profiling.md` 的 metrics 表。`islands-roam` 10 分钟里看兜底**次数和比例**，目标是 0 或接近 0；兜底多说明规划器的覆盖面不够，按报告里的形态逐条补，不改语义。

##### 6. 目标区块不在任何岛里（未加载）

和现在全拼时完全一致，**不因为借的范围变小而改变命令看到的东西**：

- 未加载的区块没有归属岛，不进 `R`；`into` 自己也没加载时，命令在 `into` 上跑，`Region::block_level` 的 `write_block` 对未加载格直接返回 false、`block_state` 读成 `VOID_AIR`。这是 4.5 已经核对过的行为：`blocks.rs::loaded` 只检查坐标是否在世界范围内、不检查加载，所以 `/setblock` 到未加载区块照样发效果包和成功反馈，`/fill` 穿过未加载区块照样只写已加载的那两头——两边都一样。
- `/tp` 到未加载区域：位置直接写进玩家，随后由 `relocate_players` 的「没有岛接手就留在原岛 / 等区块加载」路径处理；借 0 个岛不改变这一段。
- 保守盒里没加载的区块不产生岛，也不触发 `finish_light_updates`；借进来的岛在拼之前照旧各自 `ready_to_split` / `finish_light_updates`（只对借进来的岛做，别的岛一动不动）。

##### 7. 实现后的等价性验证（最重要）

1. **全拼 / 按需借双跑对照**：测试脚手架里给 `Borrow` 加一个「强制全拼」开关（`#[cfg(test)]`，正式构建恒走按需借）。同一个多岛世界、同一个随机种子、同一条命令，两份从**逐位相同**的初始状态出发（包括四个随机源、实体种子源、玩家缓冲），一份强制全拼、一份按需借，执行后比：每个岛的内容指纹（`island_split_tests::fingerprint`，含方块/光照存档字节、计划刻、方块实体、容器、组件、红石、实体、配对、玩家状态、待存标记）、岛时钟、四个随机源状态、每名玩家收到的**全部字节**（`Client::take_frames()`）、命令反馈组件（`decompose_component` 展开）和返回值。`sort=random` 的进程级 `JavaRandom` 在两份里按同样的次序各取一次，测试里用固定种子重置它以保证可比。这个对照同时验证「借进来的岛按原归属还原」——不能只比发起人岛；已有的 `assert_in_place` 每刻再核一次「每类东西都属于它该在的岛」。
2. **逐条命令逐形态的确定性用例**：第 4 节表里每条命令的每种形态（相对/绝对/局部坐标、跨岛/同岛、`@e`/`@a`/`@p`/`@r`/点名/UUID、各种 `sort` / `limit` / `distance`、`clone` 的三种 mode 和 filtered、`loot` 的四源五目标、`data` 的三源与 `from`、`execute` 能规划和兜底的形态、未加载目标、没权限、解析失败），至少各一条；用固定种子的 3–5 岛布局。每条都断言「借了几个岛」符合第 4 节表（`tp` 玩家到坐标必须是 0），防止规划器悄悄退回全拼还让对照通过。另加第 4 节的三条方块盒对抗用例、`/summon` 显式 UUID 跨岛撞车、以及「多分叉且链尾会改世界」的 `/execute`。
3. **随机模糊测试**：固定种子，随机岛布局（组数、中心、每组区块内容、玩家/牛/掉落物分布）× 随机命令 × 随机参数，跑**几千条**，每条都做 1 的双跑对照；把种子和命令原文写进失败信息，能一条命令复现。
4. **改坏确认**（不许为通过删用例）：① 规划器故意漏借一个涉及的岛；② 选择器候选枚举故意漏一个岛的实体；③ `divide` 少还原一个岛的随机源 / 玩家；④ 没把 `R` 外的玩家借进来；⑤ `tp` 非玩家实体到别的岛时漏借目的地岛；⑥ 规划期漏查 `/summon` NBT 里显式给的 UUID；⑦（第二轮）候选筛查漏掉目标玩家；⑧（第二轮）`/effect` 漏借目标实体的岛。八种都必须在 1/2/3 里报出来，任一不报就说明比较不够严；⑦⑧ 另外各用对应的那条命令单独确认（`kill <别的岛上有物品的玩家>`、`effect give @e[type=cow] slowness`）。
5. **原有对照一条不删**：`commands_reaching_other_islands_match_one_island`（多岛 vs 单岛逐刻比）、`seeing_only_the_senders_island_is_caught`、`joining_for_a_command_leaves_every_island_as_it_was`、混合驱动「都按时 = 齐步」、6.2 的拆合不改内容对照和 23 类改坏确认、不变量断言、全量对照，全部保留。计数断言从「拼了几次」改成「借了几次 / 借了几个岛」，语义不变。

##### 8. 测量

- 微基准：`world/island_split_bench.rs` 的 `unify_and_divide` 加一档「只借 1 / 2 个岛」，同一份 dense / sparse 负载、同一时段 A-B 交替多轮取中位数，报告机器负载（另一个子代理可能在编译）。
- 每类命令的停顿：剖析器已有的 `island_unify` / `island_divide` / `island_world_command`，加 `island_borrowed_islands`、`island_world_command_fallbacks`；按命令类别分组比较改前改后。
- `islands-roam` 10 分钟：改前改后各一次（同一时段交替更可靠），比 `island_unify` / `island_divide` 的 max / mean、每类命令的停顿、全拼兜底次数与比例；0 崩溃 / 0 不变量失败 / 0 判死照旧。
- 测量口径和结论写进 `docs/profiling.md` 新一节与本节，数字标明负载和取中位数的轮数。

##### 9. 实测（2026-11-19，实现后）

**微基准**（`island_unify_scaling_bench`，release，4 岛 × 4900 区块，9 轮取中位数；机器负载 89–185，另有子代理在编译，绝对值仅供本时段内相对比较）：

| 借几个岛 | dense 拼 / 拆 | sparse 拼 / 拆 |
|---|---|---|
| 全部 4 岛（改前） | 20.15 / 46.30 ms | 6.71 / 12.70 ms |
| 2 岛 | 13.19 / 29.93 ms | 4.46 / 8.45 ms |
| 1 岛 | 6.38 / 14.10 ms | 2.04 / 4.28 ms |
| 0 岛（`/tp <玩家> <坐标>`） | 0 / 0 ms | 0 / 0 ms |

**`islands-roam` 10 分钟 A-B-A-B 交替**（40 人，全量对照和不变量断言开着，`WORLD_COMMAND_EVERY=100`，端口 26502–26505；四次都 0 崩溃 / 0 不变量失败 / 0 判死 / 0 丢刻，TPS 中位 19.97–20.00；机器负载 17–112，逐轮写明在 `run.out`）：

| 轮次 | 版本 | 命令次数 | `island_unify` mean / max (ms) | `island_divide` mean / max (ms) | 借岛均值 / 最大 | 全拼兜底 |
|---|---|---|---|---|---|---|
| A | 改前 | 142 | 3.428 / 31.422 | 5.713 / 34.550 | — | — |
| A | 改后 | 137 | 0.027 / 1.716 | 0.020 / 0.953 | 1.022 / 2 | 0（0%） |
| B | 改前 | 143 | 2.691 / 9.123 | 4.917 / 28.364 | — | — |
| B | 改后 | 140 | 0.039 / 2.011 | 0.032 / 1.638 | 1.029 / 2 | 0（0%） |

压测里绝大多数要借岛的命令其实一个岛都不用拼（借岛均值 ≈ 1，即只有发起人的岛）；`defaultgamemode` 只改全局默认值，按 4.5.1 的表不拼。全拼兜底 0 次，说明规划器覆盖了这一轮压测用到的全部形态。数字与口径见 `docs/profiling.md` 第 19 节。

##### 10. 第二轮：按候选目标收紧（2026-11-20）

审查发现 `gamemode` / `kill` / `damage` / `/execute` 的盒取的是**全部玩家**（和全部实体）的位置，常用写法几乎还是借进全部有人的岛；`/effect` 规划器不认识、一律全拼。第二轮改成：

- 只读候选筛查 `select::candidates` 返回过滤后的全部候选（玩家 + 非玩家实体），和执行期共用 `matches`，仍不排序、不截断、不取随机数（`@r` / `sort=random` 取过滤后的全部候选）；`@s` 和 `distance` 按这一步的执行上下文算。
- `gamemode` 只对候选玩家算脚下盒；`kill` / `damage` 对目标的每个候选（含玩家）算位置盒，`by` / `from` 只借非玩家候选的岛；`/effect` 见第 4 节表；`/execute` 的 `as` / `at` / `positioned` / `align` 按分叉逐个模拟，`store` 的目标按零上下文另算（见第 5 节）。
- 借岛数（含发起人的岛，1 = 不拼）写死在 `narrow_commands_borrow_only_their_targets`：`gamemode creative` 1、`gamemode survival <别的岛的人>` 2、`execute as @s at @s run setblock ~ ~-1 ~ stone` 1、`effect give @s speed` 1、`effect give @e[type=cow] slowness` 3（三座岛各一头牛）、`effect clear @a` 1、`damage <别的岛的人> 1` 2、`kill @e[type=cow,distance=..5]` 1、`kill @e[type=cow]` 3、`kill @s` 1，并断言都没有退回全拼。
- 逐命令用例和模糊池加了 `/effect`、分叉上 `@s` 是牛的 `/execute`、`at` 别的岛的人之后按距离选、`damage ... by`、`positioned <pos>` 之后的相对坐标、`store ... entity` 的零上下文；逐命令用例改成每条用自己种子的布局算坐标（以前坐标按种子 51 算、跑在别的种子里，跨岛用例有一部分落空）。模糊测试 500 轮 × 8 条 = 4000 条。改坏 ⑦⑧ 在整串用例里和各自的单条命令里都抓到。
- `islands-roam` 10 分钟：`gamemode` / `kill @s` / `effect` 三类借岛均值 1.192 / 1.000 / 1.000、最大 2 / 1 / 1，全拼兜底 0；数字与口径见 `docs/profiling.md` 19.3。

##### 11. 第三轮：岛坐着不拼，命令走过去（2026-12-23，分支 `wide-commands`）

按需借救了「只碰一两处」的命令，选实体的命令还是一样贵：`kill @e[type=item]`、`tag @e[…] add …` 的候选遍布各岛，「借有候选的岛」就等于全部拼；`/execute` 没有 `run`、链里再套 `run execute`、`function`、`tag`、`item`、`ride` 这些规划器算不出来的写法直接退回全拼。这一轮谁也不先拼。改前改后的数字见 `docs/performance-optimizations.md`「选实体的命令不再让全服顿一下」一节。

执行前只分两种（`command::plan_borrow`）：只碰玩家和全局状态的借全服玩家（`Borrow::All`），别的让全部岛坐着（`Borrow::Seats`）。解析不了、没有权限的一行归前一种。规划和执行用同一套解析：数据包自己的谓词、战利品表、修饰器，链尾的插件命令都要认得，不然会被当成写错的一行，只看得到发起人的岛。

**帽子**（`region/island_hat.rs`）。一份 `Region` 里跟着命令走的东西叫帽子：全部玩家和他们的链路、发起人的岛的随机源、全局快照、排着的全局改动；其余的是地。命令开始时每个维度的玩家都借到这个维度的家（发起人的岛，别的维度取编号最小的岛），要在哪个岛上动手就把帽子换过去，只对调几十个字段，和岛有多大无关。随机源跟着帽子，所以在哪个岛上动手取的都是发起人的岛的随机数，性质 2、3 照旧成立。`swap_hat` 逐个字段解构 `Region`，以后加字段没决定归哪边就编译不过。两个岛的时钟不同时，玩家身上按岛时钟记的时刻按时钟差平移。

**座位**（`island/seats.rs`）。全部岛并排坐着。只看不动的（选择器、`if` 的各种条件、谓词、`data get`、文本里的选择器）直接看那个岛，帽子不用动：`Dims::grounds` 给出一个维度的每块地，`Dims::holder` 找拿着某个实体的，`Dims::ground` 找加载了某一格的。几个岛上选出来的实体按编号归并，先后和只有一个岛时相同。

**动手之前站好**（`command/settle.rs` 和 `CommandWorld` 的 `region_of`、`region_around`、`stand_on`、`stand_to_move`、`stand_to_place`）：

| 命令要动的 | 站到哪 |
|---|---|
| 一个生物、掉落物、盔甲架 | 它所在的岛 |
| 玩家自己的状态、发给他的包 | 不用动，玩家跟着帽子 |
| 玩家脚下的地（死亡掉东西、下载具、`gamemode` 看脚下那格） | 他站着的岛 |
| 方块盒（`setblock`、`fill`、`clone`、`loot insert`） | 盒外扩两个区块（第 4 节）碰得到的岛：一个就站过去，几个就拼起来 |
| 把实体挪到一个位置（`tp`、`data` 改 `Pos`） | 落点还在它那个岛上就站那里；不在就把两边拼起来，拆岛时按落点决定归谁 |
| 新生成的实体（`summon`、掉落物） | 加载了那里的岛；命令做完再查一遍有没有落在外面的（`gather_strays`） |
| 说不清的 | 全部岛拼起来，和以前的兜底一样 |

说不清的只剩 `place`、`locate`、`waypoint`、`test`、`fetchprofile`、`spectate`、`spreadplayers` 七个顶层命令（`settle::STANDS` 之外的 `World` 类），计进 `island_world_command_fallbacks`。一条命令里拼过的岛一直拼到它做完，所以 `/function` 里的许多条命令最多拼一次。

**加新命令时**：`CommandScope::World` 的新命令默认归「说不清」，结果一定对，只是慢。要让它不拼，把选目标、算位置写成收 `&impl Dims` 或 `&mut CommandWorld`，动手前调上表里对应的那个，再加进 `STANDS`，并在 `world/island_wide_tests.rs` 里补一类。**动作里写成 `&mut Region` 的函数只看得到戴帽子的那一个岛**：`CommandWorld` 会自动解引用成它，编译不会报错，选择器会悄悄少选。

**装了插件的服**一样换帽子。家的 `IslandPlugins` 也在帽子里；戴上帽子的岛的实体、方块钩子改接到家的桥上（`plugin::bind_visited`）：回调发的消息、排下的任务都交给家，命令做完一起落地，事件仍算那块地自己的岛的（插件的岛内槽、随机游标），和拼起来时一样，离座时再接回来。方块变化的账（`BlockChanges`）留在地上，各岛一本，发命令的是谁由 `CommandWorld::done_by` 在开头写进全部岛的账、做完清掉。`/effect` 只改玩家自己的状态，平时不用站过去；他脚下的岛上有插件听效果事件时才站，好让事件算那个岛的。插件自己声明要看整个世界的命令仍然全部拼。它别的命令在家执行，`/execute as` 到哪个岛上的实体都一样：回调本来就只看得到、动得了发起人自己那个岛（[插件 API](plugin-api.md) 的 `CommandScope::Sender`），全部拼起来时也不例外。经 `/execute in` 或 `at` 到了别的维度时没有这条限制，照旧全部拼。

**进度事件跟着玩家**：命令动别的岛上的玩家时，触发的进度事件先记在戴帽子的岛上；还玩家时按玩家分出来一起还（`PlayerTables::pending_triggers`），在他自己的岛上派发。判据的 `player` 谓词看的是他脚下的地，那块地不在时也留到回去再判（`advancement_triggers::judge_at_home`）。以前事件留在发起人的岛上，那里找不到这名玩家，就丢了；`world/island_trigger_tests.rs` 把二十几条命令和只有一个岛时逐条比。

**没加载的地方**（第 6 节）：实体被挪到或生成在哪个岛都没加载的区块里时记进 `Region::entity_data_moves`，等那个区块交付给某个岛，主控就把它交过去。这之前它停在哪个岛上和全部拼成一个时可能不同（全拼时每条命令都把它改归发起人的岛），没有玩家看得到那里。

**对照**：第 7 节的双跑对照原样保留（逐条命令、4000 条模糊、间隔带、岛数写死的那条），另加：

| 要求 | 测试 | 改坏确认 |
|---|---|---|
| 每一类选实体的命令和全部拼成一个逐字节相同：条件、链、关系、`store`、计分板、队伍、标签、杀、挪、骑乘、物品、属性、数据、函数、消息、同一刻连发……，三个种子；名单外的命令一条都不许退回全拼 | `every_class_of_selecting_command_matches_a_full_join` | `every_break_is_caught_by_commands_that_step_on_it`：12 处改坏（漏一个岛、漏选、漏玩家、不管落点、不管脚下、不按编号归并、随机源或全局快照不跟着帽子……）各配一小串命令，不改坏时两边相等，改坏时一定对不上 |
| 各岛时钟不同（丢过刻）时也一样 | `islands_on_different_clocks_match_a_full_join` | — |
| 打散重排 160 轮 × 12 步 | `shuffled_selecting_commands_match_a_full_join` | — |
| 跨维度选择、传送、复制，下界也有玩家，也由他发一遍 | `several_dimensions_match_a_full_join` | — |
| 装着什么都听的插件时，它收到的每个事件、算在哪个岛的槽和随机游标上、否掉的和排下的事都一样：三个种子的逐条命令和逐类、时钟不同、跨维度、打散 60 轮 | `a_plugin_sees_what_a_full_join_shows_it` | `unconnected_hooks_are_caught`：钩子没接到家的桥上；另外归属算错、离座不接回来、家的那一份不跟着帽子、拼好以后不认区块、给别的岛上的人加效果算成家岛的事、召唤撞号时先发事件，六处都失败 |
| 接在 `/execute` 链尾的插件命令，回调看得到的方块和实体也一样 | `a_plugin_command_ending_a_chain_matches_a_full_join` | 站到来源实体的岛上、到了别的维度不全部拼，两处都失败 |
| 发起人的岛上没有插件听效果事件、玩家脚下的岛上有时，`/effect` 的事件一条不少 | `an_effect_is_heard_on_the_island_below_its_player` | 看帽子所在的岛有没有人听，失败 |
| 对照没有空转：每一行都解析得了 | `every_wide_line_parses` | — |
| 停在没加载处的实体等加载了再交过去 | `an_entity_teleported_into_an_unloaded_chunk_is_handed_over_once_it_loads` | 不记这一笔，失败 |
| 载具连同骑手换岛，看着它的人只收一次增减 | `a_ridden_vehicle_sent_to_another_island_changes_viewers_once` | 追踪条目不跟着搬，失败 |
| 骑着的船被别的岛上的人杀掉，骑手的落点和在自己岛上杀的一样 | `killing_a_ridden_boat_from_another_island_lands_its_rider_in_the_same_place` | 「谁被甩下来」的记录不跟着玩家回去，失败 |

---

## 5. 各自的时钟

### 5.1 `time_offset` 和平移

- 一个岛一个时钟。**把 `BlockTicks.now` 改成由岛的时钟驱动**（现在喂的是 `GameTime`），`RegionTick` 和它合成一个；岛建立时的初值取当时的 `GameTime`，所以精确模式下两者永远相等、逐位一致。
- 带绝对时刻、拆合时要平移的数据 `[事实，逐个查过；2026-11-17 第 3 步动手前按「搜所有存绝对时刻的字段」重核一遍，补了标「补」的三行]`：

  | 数据 | 位置 | 现在搬区块时 | 第 3 步的 `rebase` |
  |---|---|---|---|
  | 计划刻的 `trigger_tick`（主队列和搁置表） | `mc-bamboo-blocks/src/ticks.rs` | 装盒时转相对延迟；单元 `absorb` 取 `max(now)` | `BlockTicks::rebase` |
  | 移动活塞的 `lastTicked`（`ticked_entities`） | `ticks.rs` | 绝对值，随区块拆 | 同上 |
  | 补：计划刻表自己的 `now`、每区块最近排刻时刻（`ChunkActivity` 的 `ChunkMark`，给存盘修剪和单元划分用） | `ticks.rs` | `now` 不搬；最近排刻时刻随区块拆、`absorb` 取较大值 | 同上。原来用「时刻 + 1，0 表示没有」编码，平移到 −1 会和哨兵撞上，改成存 `时刻 ^ i64::MIN`（0 仍表示没有、零初始化不变，按无符号比较保持先后） |
  | 红石火把开关记录 | `level.rs`（`RedstoneMemory::torch_toggles`） | 装盒转相对年龄 | `RedstoneMemory::rebase` |
  | 漏斗的 `last_tick_now`、`HopperSleep { since, wake_at }` | `hopper.rs` | 绝对值 | `BlockEntity::rebase`。`last_tick_age` 是相对量不动；`None`（官方读盘后的 `tickedGameTime = 0`）是绝对的 0，不平移 |
  | 熔炉 / 酿造台 / 营火的睡眠日程 `Sleep { since, wake_at }` | `behaviour/machines/cooking.rs`、`brewing.rs`、`campfire_entity.rs`、`sleep_clock.rs` | 绝对值 | `BlockEntity::rebase`；`i64::MAX`（等外部叫醒）不动 |
  | 补：方块实体表自己的 `now`、睡眠分桶 `sleeping` 的键、每个 ticker 的 `wake_at` | `block_entity.rs`（`BlockEntities`） | 装盒转相对剩余刻数 | `BlockEntities::rebase`（含上两行）；`i64::MAX` 不动 |
  | 容器的 `recheck_at: RegionTick` | `mc-bamboo-game/src/container.rs` | 装盒转相对 | `Region::rebase_clock` |
  | 讲台的 `deliver_at`、玩家传送的 `sent_at` | `lectern.rs`、`movement.rs` | 跟着玩家，绝对值 | 同上 |
  | 补：岛的时钟本身 `Region.tick` | `region.rs` | — | 同上。内部从 `u64` 改成 `i64`，平移可以到 0 以下 |
  | 红石缓存的 `now` / `started_at` / `used` / 每条记录的 `last_used` / 触发点的 `stopped_until` | `mc-bamboo-blocks/src/cache/mod.rs` | 拆合时丢 | `Region::rebase_clock` 直接换一份空的（重放和解释执行逐位相同，丢掉只损失命中） |
  | 单元划分的 `last_active` | `region/partition.rs` | 拆合时重建 | 不平移，只是统计 |

  核过、不用平移的：线程局部的 `SLEEP_CLOCK`（每次读访问前从表的 `now` 重设）；`BlockEvents` 和火把记录的入队序号（不是时刻）；`EntityStore` 的实体（`age`、`tick_count` 等都是相对量）；玩家的挖掘进度（玩家自己的 `gameTicks` 计数，跟着玩家走）；实体同步的周期计数；合成器的 `craftingTicksRemaining`（剩余刻数）；存盘冷却和 `Dirty`（`director_tick`，主控）；封禁过期和聊天（墙上时钟毫秒）；世界边界渐变（主控的 `GameTime`）。
  一处要记住的语义：漏斗 `None` 的「绝对 0」不平移，所以「平移后再跑 = 时钟本来就差 d」照样成立；但只有当别的漏斗的 `tickedGameTime`（= 时钟 − 年龄）都 > 0 时，它才和官方「读盘后的漏斗是很久以前」一致。时钟接近 0 时（全新世界的 `GameTime` 从 0 起；老存档从 `level.dat` 的 `Time` 恢复）两者可能差一刻冷却。第 3 步的随机测试因此让两边时钟都不小于 0。
- **合并时把被吸收方整体平移 `delta = 吸收方.now − 被吸收方.now`**：上表除最后两行外各有 `rebase(delta)`，`Region::rebase_clock` 一次做完（第 3 步）。不在每个区块束上存 `time_offset`（对 6.3 的修改，理由见 8.2 第 2 条）。拆分时两边时钟相同，不用平移。

### 5.2 追赶规则

- 现在：落后 2 秒以内连续追赶（`MAX_CATCH_UP`）。总设计稿 6.2 原来写的是「最多连续追赶 2 刻，之后 `下次开始 = max(现在, 理想时间)`」。两者不一致，**已定（第 9 节第 5 条，2026-11-17）：每个岛沿用现在的 2 秒**，理由是用户已经决定不追求精确节拍，而且 2 秒内追平能让卡了一下的岛的模拟时间和世界时间重新对齐。总设计稿 6.2 已同步改。
- 主控的 `GameTime` 不追赶，固定 20 TPS：主控自己很轻（基线里 < 0.05 ms / 刻）。
- （2026-11-17 第 7 步补，2026-11-18 第 10 步第三段改）**多岛关着（`islands = false`）时主控和唯一的岛共用一个节拍**：主控每刻等岛交回才进下一段串行的活，岛落后时主控跟着一起在 2 秒内追赶，`GameTime` 和岛的时钟仍然一一对应。**多岛开着、分离驱动时用 5.5 的混合驱动**：主控不等慢岛、自己不追赶，每个岛按自己欠的刻数追赶。原来这里写的「要等第 10 步……之后才真正分开」由 5.5 落实。

### 5.3 现在直接读全局游戏时间、以后要读岛的时间的地方

源头只有 4 处，其余都经过它们：

| 源头 | 位置 | 下游 |
|---|---|---|
| `run_block_ticks(region, global.time())` | `world.rs:737` → `interaction.rs:104` | `BlockTicks.now` → `World::game_time()` → 方块逻辑（约 15 处计划刻、约 40 处方块实体和休眠、2 处红石火把），以及线程局部的 `SLEEP_CLOCK`（`block_entity.rs:116-134`，`World::new` 里设） |
| `record_tick_counts` 的 `global.time() + 1` | `world.rs:568` | 剖析器的「到期计划刻数」 |
| `run_partition_stage(global.time())` | `world.rs:725` | 单元划分的 `last_active` |
| `BenchWorld::game_time` | `bench.rs:67` | 压测输入的相位 |

已经读 `region.tick` 的（约 12 处）：容器重查、讲台、传送确认、红石缓存。保持 `GameTime` 的（约 15 处）：`/time`、`SetTime`、`level.dat` 的 `Time`、世界边界渐变、战利品条件的 `game_time` / `day_time`。Director 用自己的 `director_tick`（约 12 处），留在主控不动。

（2026-11-17 第 5a 步核对时补：「战利品条件的 `game_time` / `day_time`」现在其实不读任何时间——`block_drops.rs` 的 `LootLevel` 实现对两者都返回 `None`，`/loot` 的 `LootParams` 也不带时间；以后接上时读岛的快照里的 `GameTime`。岛内真正读 `GameTime` 的只有进服序列里的 `SetTime`（`Region::start_loading_chunks`），第 5a 步起读快照；`/worldborder` 渐变读 `global.time()` 是全局类命令，在主控。）

### 5.4 岛内读 `Global` 的全部位置（2026-11-17 第 5a 步动手前核对）

按「搜所有拿 `&Global` / `&mut Global` 的函数、所有 `global.` 的读」逐个看过。「岛内」= 收包处理、岛类命令（4.4 前两类里的本岛类和可能跨岛类）、岛的各个 tick 阶段；全局类命令以后在主控执行，读权威副本，不算。

| 读的地方 | 读什么 | 第 5a 步 |
|---|---|---|
| 方块逻辑、实体碰撞、移动校验、挖掘 | 规则的方块快照、天气快照、世界边界 | 原来 `Region` 上的 `block_rules` / `block_weather` / `world_border` 三份快照并进 `GlobalView`（`region.global.*`），发布时机不变 |
| 命令反馈、命令方块 | `send_command_feedback` / `log_admin_commands` / `command_blocks_work` | 同上，原来是 `Region` 上的三个布尔 |
| `chat::on_chat` | 发送者的队伍前后缀（`scoreboard().format_player_name`） | 读快照的计分板。**第 2 节第 8 行没写**：聊天也读计分板 |
| `/tellraw`、`/title`（`command/text.rs::resolve` 的 `score` 组件） | 分数 | 读快照的计分板；`/scoreboard`、`/team`、`/bossbar` 解析组件参数时仍读权威副本（全局类） |
| `gamerules::on_request_values` | 全部规则的值 | 读快照 |
| `command::admin::tick_idle` | 闲置分钟数 | 读快照（第 2 节第 11 行已写） |
| 进服序列的岛内部分（`World::on_join` → `Region::add_player` / `start_loading_chunks`） | 默认游戏模式、世界出生点、种子哈希、难度包、时间和主世界时钟、天气、边界 | 读快照。Tab 名单、OP 名单复查、`remember_player`、计分板和 Boss 栏的进服包仍在主控 |
| `/loot`、`/random` | `WorldState.sequences`（按世界种子建的随机序列；`/loot` 经 `get_random_items_with_seed` 的内部可变性推进它，`/random` 直接取） | **不是只读，进不了快照。第 2 节第 15 行漏了这一份**（只写了 `Region.loot_sequences`）。按第 15 行「随机源归岛」，第 5b 步搬到岛上 |
| `/gamemode`、`change_game_mode` 包、`chat_session_update`、客户端设置的帽子 | 写 Tab 名单 | 写，第 5b 步变效果（`GlobalEffect::GameMode` / `ChatSession` / `Hat`） |
| `set_game_rule` 包 | 写规则 | 写，第 5b 步权限在岛上查、改规则作为效果（`GlobalEffect::GameRules`） |
| `ServerPlayer.doTick` 的六个只读准则（`tick_criteria`） | 写计分板 | 写，第 5b 步「岛算、主控应用」：`lastRecorded*` 搬到 `Player` 上（官方也在 `ServerPlayer` 上），岛比对后交回 `GlobalEffect::Criteria`，主控只在有目标跟踪这些准则时才拿可写的计分板。第 5a 步的只读预检 `criteria_pending` 随之去掉 |
| 玩家离开（`on_leave`） | 写 Tab 名单、Boss 栏在线集合，读「离开了游戏」 | 第 5b 步补：原来直接改 `Global`，改成 `GlobalEffect::LeaveMessage` / `Left` |

`GlobalView` 的发布时机：每刻开头、边界推进后、天气和时间推进后，以及只有一个岛时每处理完一条入站消息、每次准则写入、每次压测回调之后（这些地方以前会直接改 `Global`，重发保证岛读到的永远是最新的，逐位一致）。第 5b 步起玩家请求不再直接改 `Global`，改成「端口应用一条会动到快照的效果后重发」（全局类命令、`set_game_rule` 包、准则写入）；主控队列的消息（进服、延迟、名单重载、控制台命令）仍然每条处理完重发。规则和计分板在 `Global` 里改成 `Arc` 共享，发布只加引用计数，写的时候 `Arc::make_mut` 才复制。直接改快照字段的几处测试和测量脚手架（`force_chunks_unpaced` 关随机刻、两处多阶段生成测试、一处计分板测试）改成改权威规则再发布，否则会被下一次发布覆盖。

### 5.5 混合驱动（第 10 步第三段，2026-11-18）

**用户的决定**：每一刻主控把能派的岛派给 tick 线程池，只等到这一刻的截止时间；到点没回来的岛这一刻不等，主控和别的岛照常进下一刻，慢岛自己落后、之后按 5.2 追赶。目标是一个岛过载只拖慢它自己。所有岛都按时回来时，每一步的先后和以前「全部等齐」的分离驱动一行不差。

**在哪种配置下生效**：多岛开着（`islands = true`）且分离驱动（`island_threads ≥ 1`）。`islands = false` 的分离驱动仍然每刻等唯一的岛（5.2 第三条）；齐步（`island_threads = 0`）不变，仍是逐字节确定的对照模式。

#### 5.5.1 一刻的结构

| 段 | 做什么 | 对没停放的岛 |
|---|---|---|
| ⓪ 收岛 | 不等待地收下已经交回的岛，逐个「落地」（见下），再试一遍排着队的事 | — |
| ① 开头 | 停放的岛收信（投给还不存在的岛编号的信先建空岛再收）；主控收入站消息；边界、天气、时间 | 信留在邮筒里；它的玩家的队列不取；天气帧进它的出站队列 |
| ② 派出 | 停放的岛全部派出；没停放的岛欠一刻。主控推进 Director；然后等到截止时间或者全部回来 | 不等 |
| ③ 收尾 | 这一轮回来的岛按编号落地；延迟广播；刷出站缓冲；存盘名单；`/save-all`、关服、名单变更；拆合 | 报告和名单先存在主控手里 |
| ④ 追赶 | 还有时间时：停放着、还欠刻的岛做完「开头」里属于它自己的那几步再派出去，回来就落地，直到不欠或者到点 | — |

- **截止时间**：`World::run` 给的是这一刻按计划的开始时刻 + 50 ms。直接调 `World::tick`（测试、测量脚手架）不给截止时间，等全部岛回来，这就是确定性的「都按时」。
- **主控不追赶**：混合驱动下主控落后了直接从现在重新计时，不连续补刻（否则补的那几刻截止时间已经过了，所有岛都会被判成迟到）。
- **岛的状态**：停放（在主控手里）/ 运行中（在 tick 线程上，这一刻还没到点）/ 落后（运行中并且已经错过了至少一次派出）。主控手里每个岛的槽位记着它**欠几刻**；岛不在时槽位里留一份它的玩家编号（岛不在时没人能进出它，名单不会变），主控靠它知道「这名玩家在一个没停放的岛上」。
- **欠刻和追赶**：每次第 ② 段派出时不在的岛欠刻加一；岛回来落地时欠刻超过 40（2 秒）就清零并记一条警告（丢刻，它的时钟从此比别的岛慢这么多，合并时按 5.1 平移），否则留着在第 ④ 段连续追。岛的时钟只在它自己跑一刻时加一，所以追平以后和别的岛相同。
- **落地**（岛回到主控手里时，主控线程上）：① 放回槽位；② 按顺序执行它不在期间排给它的出站投递（5.5.3）；③ 收下留给它的存盘名单；④ 回执交给 Director、排队的全局改动由主控应用；⑤ 取走它的名单改动；⑥ 刷它的出站缓冲、存盘报告存到主控手里。第 ③ 段里一轮回来的岛按编号做完 ②–⑤、发延迟广播，再一起做 ⑥，和以前的先后相同。
- **新岛的模板**：建空岛原来照家岛抄配置和时钟；家岛不在时照编号最小的停放着的岛抄，一个停放的都没有就等。
- **线程池不让岛排在某一条忙线程后面**：岛先回上次跑它的线程，它忙着就给一条空着的；全都忙着时进公共队列，哪条线程先空出来哪条跑。原来是「排到手里岛最少的那条线程后面」，那条线程上要是正跑着一个卡死的岛，排在它后面的健康的岛就再也回不来。隔离的前提是 tick 线程够用：线程数少于同时在跑的岛数时，岛要等别的岛跑完才轮得到（`island_threads` 的缺省值现在是 1，多岛缺省打开时要一起调，见 5.5.8）。

#### 5.5.2 主控的事分四种做法

唯一入口仍是 `World::on_master`。岛没停放时：

| 做法 | 用在哪 | 规则 |
|---|---|---|
| **当场做，谁都不借**（`Borrow::Nobody`） | 进服的全局部分、离开、聊天会话、Tab 帽子、岛交回的计分改动、数据包函数里只碰 `@s` 和写出来的名字的计分 / 命令存储 / 计划事件的写 | 别的岛停放着也不搬玩家：给他们的那一份全部按先后收集，做完当场交给停放的岛，没停放的进出站队列。做的事不能看别的岛上的玩家；拿不准的归下一行 |
| **当场做 + 延后投递** | 聊天、改模式包、岛交回的其他全局改动、天气和延迟广播、命令补全（取自选中实体的除外，见下一行） | 只借**停放着的**岛的玩家，当场做；给没停放的岛的那一份按顺序进它的出站队列，它落地时由它自己发（5.5.3）。发起人的状态当场就改，他后面的包照新状态处理 |
| **等全部岛停放** | 玩家命令、`tag … remove` 和 `attribute … modifier …` 的补全、改规则包、控制台命令、白名单重载、`/save-all` 和它的反馈、自动保存 | 整件排队。玩家发起的连同他**之后的入站消息**一起按原来的先后排在他自己的队列里（所以命令的结果仍然排在他后面的包之前）；主控发起的排在主控的队列里。全部岛停放的那一刻（第 ⓪ 段、每次落地之后）按排队的先后依次做，一件不丢、一件不重 |
| **等某一个岛停放** | 这名玩家自己的岛没停放时他的请求和离开（经主控队列来的）；进服的目标岛没停放 | 排在他自己的队列里，那个岛停放时做 |

- **「发起人自己的岛一定是停放的」是否成立**：玩家的请求和离开走他自己的队列，队列挂在玩家身上、跟着岛走，主控只取停放着的岛上的队列，所以经玩家队列来的请求处理时他的岛一定停放着。两个例外：经主控队列来的请求（测试和没有玩家队列的入口）和**进服**（玩家还不在任何岛上，目标岛可能没停放）。两种都按上表最后一行排队；进服先挂票、问分区器要目标岛，目标岛没停放就等，期间这名玩家算「正在进服」，票不会被当成离开撤掉；等待期间收到他的离开就撤票、整条队列作废。
- **命令的规则是「等」**：玩家命令里的 `@a` / `@e` / 玩家名可能指向任何岛上的人，命令的实现只看得到借来的玩家，所以有岛没停放时整条命令等，不会只作用于停放的岛、漏掉目标。代价：有岛落后时发命令的人自己的入站消息跟着等（通常不超过慢岛的一刻）；岛卡死时发过命令的人会一直等到它回来或关服。把不涉及别的岛的命令识别出来当场做留到第 d 段前（见「没做的」）。
- **全部岛停放的时刻怎么来**：慢岛每跑完一刻都会回到主控手里一次。有等全部岛的事排着时，第 ④ 段不再把回来的岛派出去追赶，留到下一刻的第 ⓪ 段；那时按时的岛都停放着，只要没有别的岛正跨着这个时刻在跑，排着的事就能做。两个以上的岛长期错开着落后时可能要等好几刻才碰上，卡死的岛回来之前碰不上（见「没做的」）。
- **时钟不同的岛之间借玩家**：玩家身上按岛时钟记的绝对时刻只有传送确认的 `sent_at` 和讲台待发格子的 `deliver_at`。借出时记下原岛的时钟，放进另一个岛时按两岛时钟差平移，还回去时再平移回来（原来这里是「两岛时钟必须相同」的断言）。

#### 5.5.3 延后投递（岛的出站队列）

主控手里给每个没停放的岛留一条有序的队列，条目有：给所有人的帧、给除某人以外所有人的帧、给某一名玩家的帧、踢人、**在这个岛上执行的一小段投递**（系统消息要逐个看接收者的聊天可见性、命令反馈要逐个看是不是 OP、签名聊天要逐个接收者打包）。主控当场做一件事时，借来的岛的出站链路打开「收集」，上面这些写不到的部分按发生的先后记下来，做完以后给每个没停放的岛各抄一份。

- **顺序**：一个岛的队列按主控做事的先后排，落地时原样执行，所以同一来源的先后、不同来源之间的先后都和主控上的先后相同。
- **签名聊天**：每名接收者的 `next_index`、签名缓存、待确认名单只由他所在的岛在投递时改。延后投递时消息仍按主控接受它们的先后到达这个岛，一条消息引用的「发送者见过的签名」对应的消息一定更早被接受、更早进队列，所以接收者打包时缓存命中的情况和当场投递完全一样；他之后的确认（`ChatAck`、聊天包里的 `last_seen`）对的是他自己岛上的待确认名单，也一致。接收者的聊天可见性和链路是否还开着在投递那一刻看。
- 岛停放着时不进队列，当场写（和以前一样）；岛落地时先清空自己的队列再做别的，所以**停放着的岛的队列一定是空的**，拆合不用搬它。

#### 5.5.4 拆合

`settle_islands` 不再要求全部岛停放。按登记的先后看每一条拆合：卷进去的岛都停放着、并且没有被更早的一条还没做的拆合卷进去，就照做；否则留着，它卷进去的岛记成「挡住」，后面碰到这些岛的拆合也跟着留，保持同一批岛上的先后。跨岛的玩家要两边都停放才搬。空岛只拆停放着的。不变量断言只在全部岛停放时做。两个时钟不同的岛合并照旧按 `delta` 平移；被吸收方欠的刻随它的时钟一起并掉。

#### 5.5.5 不借玩家、原来要求全部岛停放的地方

| 地方 | 混合驱动下 |
|---|---|
| `broadcast_all`（天气、延迟） | 停放的岛当场写，没停放的进出站队列 |
| `publish_global` | 只发给停放的岛；岛每次派出之前都重发一次，所以它跑的那一刻读到的一定是最新的 |
| 存盘名单的拆分 | 位置按 Director 记的归属找岛；归属的岛没停放时这份名单存在主控手里，落地时并进它的名单（「放回改动集合」那份不会丢）。岛的存盘报告在落地时取走存在主控手里，下一次排名单时一起用 |
| `/save-all`、自动保存 | 等全部岛停放（5.5.2） |
| 开头收信 | 只有停放的岛收；投给不存在的岛编号的信先建空岛（上一任的疑点 3：只有强加载票、没有玩家的新岛在分离驱动下原来永远建不出来） |
| 关服 | 先把不在的岛收回来，总共最多等 `island_stop_timeout`（10 秒）；都回来了就落地、把排着的事按顺序做完，再照原来的顺序关服。到点还有岛没回来：停放着的岛照常存玩家、收回并写出区块，没回来的岛上的区块列进日志（第 7 步的超时路径，按岛分开） |
| 岛 panic | tick 线程接住，交回时带着载荷。主控落地时发现就不再跑任何岛，把别的还在跑的岛收回来（同样的上限），然后在主控线程上原样抛出。别的岛的数据不受影响 |

#### 5.5.6 跨线程共享的东西

| 东西 | 归谁 | 什么时候能碰 |
|---|---|---|
| 岛（`Box<Island>`） | 停放时归主控，派出后归那条 tick 线程，交回后又归主控 | 靠拿走 / 放回转移，同一时刻只有一方拿得到；没有锁、没有新的 `unsafe` |
| 实体 ID 分配器（`Arc<AtomicI32>`） | 进程级 | 任何线程，原子加 |
| 派出队列（每条线程一条，加一条公共的）和每条线程手里的岛数 | 线程池，一把锁 | 主控派岛、tick 线程取岛的那一下拿锁；岛跑的时候不拿 |
| 交回通道 | 线程池 | tick 线程发、主控收 |
| `Global`、Director 宿主、邮筒、岛的出站队列、欠刻、排着队的事 | 主控 | 只有主控线程 |
| 玩家的入站队列收端 | 跟着玩家（在岛上） | 只有主控线程在岛停放时取 |
| 玩家的出站链路 | 跟着玩家（在岛上） | 岛在 tick 线程上时由那条线程写，停放时由主控写 |

#### 5.5.7 测试专用的钩子

`Master::stall_island(岛, 从第几刻, 到第几刻)`：这几刻里这个岛派出去以后不回来（tick 线程上在这一刻开头等一个闸），主控不等它；过了这几刻的第一个第 ⓪ 段主控开闸、等它回来。不靠睡眠和运气，结果是确定的。只在测试下编译。

#### 5.5.8 没做的、留到第 d 段前的

1. （**已解决，见 4.5**）命令里的方块坐标和 `@e` 仍然只看发起人所在的岛（上一任记的限制）。原因：命令的实现拿到的是一个 `Region`，要按位置路由就得把命令拆成按岛的子命令、反馈由主控汇总（4.4 原来的设计），是对命令执行框架的改动，不属于驱动这一段；现在「等全部岛停放再借玩家」保证了不漏玩家，但不解决别的岛上的方块和非玩家实体。
2. 不涉及别的岛的玩家命令也要等全部岛停放（5.5.2）。
3. 有等全部岛的事排着、而两个以上的岛长期错开着落后时，没有「强制凑齐」的机制。岛卡死期间等全部岛的事做不了这一半**已解决，见 5.6**（判死以后不再等它）。
4. 多岛缺省仍然关着；性能测量是第 c2 段。`island_threads` 的缺省值仍是 1：一条线程时慢岛占着线程，别的岛照样要等它，缺省打开多岛时线程数要按核数一起定。
5. （**已解决，见 5.6**）岛卡死（不是慢，是再也不回来）期间：它的出站队列一直攒着不清；它的玩家、和发过命令在等它的玩家的入站消息一直占着连接层的在途配额（4096 条），用完以后连接层按 `TooManyRequests` 断开他们；发过命令又断开的玩家要等它回来才从世界里移除。卷进一条「和慢岛合并」的拆合的岛，区块信件跟着被扣到合并做完。

#### 5.5.9 实现和测试（2026-11-18）

代码：`world/island_hybrid.rs`（一刻的收岛 / 派出 / 等待 / 落地 / 追赶、排队、延后投递、存盘名单的分配、关服收岛、测试钩子），`world.rs`（各段改成只碰停放着的岛、进服拆成两半、`on_master` 借停放的岛并收集给不在的岛的投递），`world/island_runtime.rs`（拆合跳过卷进不在的岛的），`island.rs`（槽位记不在时的玩家名单和欠刻）、`links.rs`（收集）、`island_pool.rs`（公共队列）、`region/island_split.rs`（借玩家按时钟差平移）。没有新的 `unsafe`。

测试在 `world/island_hybrid_tests.rs`，直接调 `World::tick`（不给截止时间）加 `stall_island` 是确定的；每条带 240 秒上限。

| 要求 | 测试 | 改坏确认（都核对了失败的文字是那一处） |
|---|---|---|
| 都按时 = 齐步，逐字节 | `hybrid_with_every_island_on_time_matches_lockstep`：两个种子，齐步对 4 条 tick 线程，26 刻里 16 步跨岛的命令、聊天、控制台命令、按名随机序列，每刻比每组的内容、时钟和每名玩家收到的全部字节。两个世界一步一步一起搭、同一刻并拆一次对齐随机源（两边交付的时刻不同，单独搭出来的历史长短不一）。不含换岛和进出服（会挂票，分离驱动的交付本来就晚一刻） | 混合那份不借玩家 |
| 都按时时结果与线程数无关 | `on_time_hybrid_does_not_depend_on_the_thread_count`：1 条对 8 条线程，30 刻里带进服、离开和三次换岛的传送，每刻比每个岛上每组的内容和每名玩家收到的全部字节 | — |
| 慢岛只拖慢自己、追赶后时钟和内容正确 | `a_slow_island_only_slows_itself_and_catches_up`：慢 8 刻，慢的岛分别是三组（含家岛）；对照是没有慢岛的同一个世界。慢的每一刻健康的组的内容、时钟、玩家收到的字节和对照相同；回来的那一刻慢岛的时钟、内容和对照相同、不欠刻；之后连它的玩家收到的字节也和对照逐刻相同 | 不追赶 |
| 欠刻超过 2 秒丢掉 | `ticks_owed_beyond_two_seconds_are_dropped`：慢 45 刻，回来以后欠刻清零、时钟慢 44 刻，再合并不出错 | — |
| 排队的事按原来的先后各做一次 | `work_held_for_a_slow_island_runs_in_order_exactly_once`：慢岛不在时发 3 条控制台命令、2 名玩家各一条命令、其中一名紧跟一条聊天和一次移动；回来之前谁都没收到、移动没被处理，回来以后每名玩家（含慢岛上的）按排队的先后各收到一次 | 倒着做；排进来就丢；命令不等全部岛 |
| 发往慢岛的聊天都送达、顺序正确 | `chat_for_a_slow_island_arrives_in_order`：两个健康的岛上 5 条聊天，慢岛回来以后它自己的玩家再说一句；每名玩家收到的聊天包（含他自己的消息序号）和对照逐字节相同。用的是不带签名的聊天；带签名时签名缓存的正确性见 5.5.3 的推导，没有单独的测试 | 倒着发；丢掉；抄两份 |
| 涉及慢岛的拆合推迟后仍然发生 | `merges_involving_a_slow_island_wait_and_still_happen`：四个岛，「慢岛并进家岛」先登记、「另外两个岛合并」后登记；后一条照做，前一条留到慢岛回来。合并前后慢岛那一组的指纹逐行逐项比，除了绝对时刻整体平移 4 刻以外相同 | 卷进不在的岛的拆合直接丢掉 |
| 时钟不同的岛之间借玩家 | `borrowing_players_across_different_clocks_rebases_their_instants`：借出方时钟慢 7 刻，传送确认的 `sent_at` 和讲台的 `deliver_at` 在借来的岛上离「现在」的距离不变，还回去原样 | 不平移（差 7 刻） |
| 投给不存在的岛编号的信 | `mail_for_an_island_that_does_not_exist_yet_creates_it` | 不建岛（区块永远交付不了） |
| 进服、离开 | `a_join_waits_for_its_island_and_keeps_its_ticket`、`leaving_while_the_join_still_waits_cancels_it`、`joins_and_leaves_reach_a_slow_island_later_in_order` | — |
| 全服广播、存盘 | `master_broadcasts_reach_a_slow_island_when_it_lands`、`paced_saves_do_not_wait_for_a_slow_island`、`save_all_waits_for_a_slow_island_and_then_saves_everything`（直接读区域文件） | — |
| 卡死、panic | `a_stuck_island_is_left_behind_and_the_others_are_saved`（真的截止时间，主控 6 刻不等它，关服等够超时后停放着的岛上的改动在盘上、锁放掉）、`an_island_panic_is_raised_even_with_another_island_stuck`、`a_healthy_island_never_queues_behind_a_stuck_one`（两条线程三个岛） | 线程都忙时排到一条线程后面 |
| 多线程烟雾 | `slow_islands_under_a_real_deadline_keep_every_invariant`：1 / 4 / 8 条线程，每刻只等 8 ms，两个岛（含家岛）每刻真的睡 12–30 ms；200 刻随机的聊天、玩家命令（含 `@a` 和跨岛传送）、控制台命令、进服、离开、改模式。断言这一遍真的碰到了迟到、排队和延后投递；收尾后全部不变量成立、每名在线玩家恰好在一个岛上、出站队列发完 | — |

原有的三组对照（多岛 = 单岛、分开跑 = 一起跑、跨岛）、24 类漏搬改坏确认、panic 和卡住的测试一条没改，全部通过（它们直接调 `World::tick`，等全部岛回来）。

### 5.6 岛卡死的兜底：判死（第 10 步 c 段的前提一，2026-11-18）

5.5 的混合驱动让慢岛只拖慢自己，但**再也不回来**的岛（死循环、死锁）会让等全部岛的事永远做不了（含控制台 `/stop`），它的出站队列无限增长，卷进「和它合并」的岛的区块信件被扣住。这一节给出兜底。只在混合驱动（多岛开着、分离驱动）下生效；`islands = false` 的分离驱动只有一个岛、主控每刻等它，仍然只能靠关服信号（它卡死时世界里已经没有别的东西可跑）。

#### 5.6.1 什么叫死

**一个岛的同一刻在 tick 线程上连续跑了超过 `island_dead_timeout`，主控把它判为死岛。** 判定只看「开跑以后过了多久」（线程池记着每条线程手里那一刻的开跑时刻），排在公共队列里等线程的岛不算——线程数少于岛数时，一个卡死的岛占着线程，排在后面的健康的岛不能跟着被判死；卡死的那条线程被替换以后它们就轮得到。

- **缺省 30 秒**（`WorldConfig::island_dead_timeout`，`bamboo.toml` 的 `island_dead_seconds`，取值 5 到 3600，超出的回落到 30；环境变量 `BAMBOO_ISLAND_DEAD_SECONDS` 在运行时盖过它、不写回文件；桌面端界面上没有这一项，用缺省或环境变量，保存设置时保留文件里原来的值）。理由：正常的慢以「落后 2 秒以内追赶、超过就丢刻」为界，30 秒是它的 15 倍，一次很重的命令或者区块洪峰到不了；官方看门狗 `max-tick-time` 是 60 秒，比它短，判死先于整个服被当成卡死；连接层每条连接的在途配额是 4096 条，客户端每秒二三十个包，约两三分钟用完，30 秒时发过命令在等的玩家还没被 `TooManyRequests` 断开。
- **判死不可逆。** 判死的那一刻主控就把这个岛从表里拿掉、按下面的清单收拾。那条线程以后即使跑完了，交回的岛整个丢弃（5.6.4），不并回世界：它的内容从判死起就和世界脱节了（它的区块可能已经从磁盘重新加载、被别人改过）。
- **认岛不认编号。** 每次派出给一个只增不减的派出号，岛回来时拿派出号对槽位；对不上（槽位已经没了，或者同一个编号后来建了新岛）就是死岛回来了。岛的编号会被分区器复用，不能拿来认。
- **在哪里判**：每次不等待地收下已经交回的岛之后（第 ⓪ 段和第 ④ 段）；等岛的每一个时间片里（没有截止时间、等全部岛时也能等出头）；关服收岛时。先收交回、再判，刚好跑完的岛不会被误判。判定和放弃线程之间那一刻刚好跑完的（线程池说它已经不在跑了）也不判：交回在通道里，下一次收岛照常落地。出站队列满的岛还排在线程池的队列里没开跑时也不判，原样拿回来落地（它的出站队列因此发掉了），欠一刻。

#### 5.6.2 判死那一刻做什么（主控线程，按顺序）

第 1–7 步在判定的那一刻当场做完（可能是在等岛的时间片里，别的岛还没回来，或者刚回来、还没落地）：它们只碰主控自己的表、推 Director、往邮筒投信，不动别的岛。只有第 6 步里「让别的玩家看到他们离开」要借全部玩家，留到岛都落地了的时点（`hold_funerals`，在排着队的事开做之前）。拆合（分区器因为撤票、丢区块定下的）照常留到下一次 `settle_islands`：刚回来、还没落地的岛手里还有没交给 Director 的回执，这时照做拆合会撞上它们。

| # | 做什么 | 说明 |
|---|---|---|
| 1 | 错误级别的日志 | 哪个岛、卡了多久、欠几刻、多少名玩家（编号和名字）、它拿着的全部区块、原因（超时 / 出站队列满 / 关服没回来）。写明「这些区块自上次存盘以来的改动丢失」 |
| 2 | 线程池放弃那条线程 | 那条线程不再接活，立刻补一条新线程（5.6.4）；排在公共队列里的岛由新线程接着跑 |
| 3 | 从岛表里拿掉槽位 | 之后「全部岛停放」不再算它。家岛不能没有：家岛死了当场换上一个空的家岛（见下「家岛」） |
| 4 | 丢掉主控手里只属于它的东西 | 它的出站队列（5.5.3）、留给它的存盘名单、欠刻。测试钩子里它的闸交给「僵尸」名单，免得同编号的新岛被当成卡住的 |
| 5 | 踢它的玩家 | 玩家的出站链路在死岛里，主控够不着。进服时主控给每名玩家留了**第二个出口**（`PlayerSink::second_handle`，指向同一条连接的出站队列）；判死时主控经它发一个带原因的 `disconnect` 包并关闭连接。这是「只有玩家所在的岛写他的缓冲」的唯一例外：连接层的出站队列收到关闭以后就结束了，那条线程之后再写的帧都被丢掉，不会夹在断开包后面 |
| 6 | 把这些玩家从全局状态里拿掉 | 票（`PlayerMoved { to: None }`，只推 Director，不在这里照做拆合）、票中心和方向、跨岛途中表、第二出口、他们排着队的入站消息（连同占着的在途配额）当场清。先撤票再丢区块（第 7 步）：只有这些玩家要的区块就不用再从磁盘读一遍。「离开了游戏」、Tab 名单移除、Boss 栏在线集合走和正常离开相同的两条全局改动（`LeaveMessage`、`Left`），在岛都落地的时点做：有停放着的岛就当场发（和正常离开一样，不在的岛经出站队列补发），一个停放的岛都没有时作为主控的一件事排队。不和排着的控制台命令排先后，是为了让「离开」一定排在同一账号重进之前（Tab 名单按 UUID 增删，晚到的移除会把重进的人删掉）。关服时判死的不发（大家马上都被踢）。计分板的分数和官方一样留着。玩家存档停在上次存盘（他身上的东西在死岛里） |
| 7 | 区块 | 见 5.6.3 |
| 8 | 把排着队的事里能做的做掉 | 等全部岛的事（`/stop`、`/save-all`、自动保存、控制台命令、玩家命令）现在等得到了；被它挡住的拆合下一次 `settle_islands` 照做（卷进去的岛「不存在」，不再是「不在」） |

**家岛**：编号 0 的岛一直要在（`Islands` 的 `Deref`、打报告的剖析器）。主控另外留着一份从不派出的**空白岛**（开服时从家岛拆出来的空 `Region`，只当模板用）。家岛判死时从空白岛拆一份空的换进槽位，时钟设成「它要是没卡住现在该有的时钟」（派出时的时钟 + 1 + 欠的刻数），全局快照当场重发，剖析器从空的开始。只有一个岛（所有人在一起）时卡死的就是家岛，这是最常见的情形，所以不能依赖「别的停放着的岛当模板」。

#### 5.6.3 它拿着的区块

数据在卡死的线程手里，拿不回来；上次存盘以来的改动丢失（日志第 1 条）。要让世界接着用这些位置：

- **哪些区块算它的**：在判定的那一刻算（家岛马上换成同编号的新岛，以后再按编号查会把新岛的区块算进来），三处并起来，只留 Director 还记在 region 一侧（`Delivering` / `Region` / `Reclaiming`）的：Director 记成 `Region(它)` 的；派出时槽位记下的「还没回执」的位置（它信箱里没交付的盒子和没收回的位置、这一刻开头收信产生的回执里刚交付 / 刚收回的，和记玩家名单同一处）；主控邮筒里投给它、它还没取的收回信说到的位置（Director 记着 `Reclaiming`，不带岛编号，只能从信上看出是谁的）。已加载的区块不用在派出时抄一份：回执交过的 Director 都记着 `Region(它)`。邮筒里还没取走的 `Deliver`（盒子没进过死岛）不算。
- **Director 新事件 `Event::Lost { positions }`**：对其中归属是这三种之一的记录，照「收回但没有盒子」处理——删掉记录（代数作废，之后迟到的回执全部对不上）；票还想要它（等级仍在 44 以内）就当场按「新加载」重建一条记录，代数接着往上数，进读盘队列。读盘照常先看停放表和写盘途中的缓冲、再读磁盘、没有就生成，所以**重新加载出来的是上次存盘的内容**。宿主照常把归属变化喂给分区器（`note_owner`），`Forgot` 清掉每区块的存盘记账（上次写盘的版本号、冷却）。
- **邮筒**：投给它、它还没取的信留在主控手里。其中的 `Deliver`（盒子完好，没进过死岛）留着，同编号的新岛建出来以后照常收；说到丢失位置的 `Reclaim` / `Levels` 从所有岛的邮筒里删掉（它们的代数已经作废）。
- **票**：玩家票随第 6 步撤掉；强加载票等别的票还在，对应的区块重新加载。分区器里这些 section 仍然记在原来的编号下（票想要的集合没变），重新加载的交付投给这个编号，下一刻开头「投给不存在的岛编号的信先建空岛」（5.5.5）把新岛建出来——**新岛复用旧编号**，所以前面要按派出号认岛。
- **实体 ID**：分配器是全部岛共用的一个原子计数（`EntityIds`，同一个 `Arc`），死岛上的实体占过的号不回收；重新读盘的实体照常领新号、取新种子。僵尸线程还在跑的话也可能再领号，只增不减，不会撞。
- **存盘**：已经编好、在队列里或者写盘途中的快照照常写完（那就是「上次存盘」）；判成脏但还没轮到拍的位置从待办里去掉（没有东西可拍了）。

#### 5.6.4 那条线程

Rust 不能安全地杀线程，也不用 `unsafe`。判死时线程池把那条线程标成「放弃」：不再给它派岛、不再把它算进活着的线程数、关池子时不等它，同时补一条新线程（名字接着编号）。它要是哪天跑完了，把岛交回（主控按派出号认出来丢弃，记一条警告），然后发现自己被放弃了就退出。

**泄漏的上界**：每判死一次，在那条线程回来之前泄漏一条线程（64 MiB 的栈只是保留的地址空间，实际占用是它用到的那部分）和那个岛的内存（它的区块、实体、玩家对象）。线程池最多补 `MAX_ABANDONED_THREADS = 8` 条；第 9 次判死不再补线程，活着的线程数因此减一，减到 0 时派岛失败，走世界线程原来的崩溃路径（「tick 线程全没了」）。所以最坏情况是 8 条卡死的线程加 8 个岛的内存，之后服务器不会带着越来越少的线程硬撑。反复判死通常是同一处存档内容每次加载都卡死，重启也解决不了，得由人处理；日志里每次都有区块清单。

#### 5.6.5 出站队列的上限

岛没判死之前，主控给它攒的出站投递（5.5.3）最多 `MAX_FAN_OUT_ITEMS = 16384` 条、帧的总字节数最多 `MAX_FAN_OUT_BYTES = 16 MiB`，超过任一个就**提前判死**（原因记为出站队列满），不丢包。理由：队列里是这个岛的玩家必须按顺序收到的东西（Tab 名单的增删、签名聊天——每名接收者的消息序号和签名缓存靠它连续），丢中间几条比断开更糟：客户端的名单和聊天链会和服务端永久对不上，而且没有任何迹象。攒到这个量的岛已经很久没有把任何全局消息交给它的玩家了，对这些玩家来说和断开没有区别。上限放得很宽（落后 2 秒的岛通常只有几十条），正常的慢碰不到。

#### 5.6.6 关服

「关服时最多等 10 秒」和判死是同一套：收到关服请求后，主控最多再等 `island_stop_timeout`（10 秒）让不在的岛回来；到点还没回来的岛**按 5.6.2 判死**（原因记为关服没回来，同样的日志、同样的收拾，玩家收到的是关服的断开原因），之后世界里只剩停放着的岛，走平常的关服顺序（存玩家、收回并写出全部区块、`level.dat`、放锁）。已经因为超时判过死的岛不用再等。判死那一刻正好跑完的岛不判死，再收一次交回、照常存。岛 panic 时收齐别的岛再抛出的那条路径（5.5.5）同样用这 10 秒，到点没回来的不判死、直接抛（世界线程反正要崩）。`islands = false` 的分离驱动（只有一个岛）不判死，关服时它不回来仍走原来的「不等它、只写主控手里的东西」（`shut_down_without_island`）：那时世界里没有别的东西可以接着跑，判死和不等它是同一个结果。

#### 5.6.7 测试钩子

`World::stall_island(岛, 1, u64::MAX)` 让岛永远不回来（闸不开）；`World::age_island(岛, 时长)` 把线程池里它那一刻的开跑时刻往前拨，下一次判定就超时——不靠睡眠。`World::release_stalls_for_test()` 开闸，让僵尸回来（测「判死后又回来」，以及每条测试收尾时放掉线程）。真线程的烟雾测试用真的截止时间和很短的 `island_dead_timeout`。

#### 5.6.8 实现和测试（2026-11-18）

代码：`world/island_death.rs`（判定、判死、离开公告、僵尸丢弃、测试钩子）、`island_pool.rs`（派出号、开跑时刻、`overdue` / `withdraw` / `abandon`、补线程）、`island.rs`（`Away`、`Islands::bury`、空白岛）、`director_host.rs`（`lose_chunks`、`posted_reclaims`）、`mc-bamboo-world` 的 `Event::Lost`、`links.rs`（`kick_through`、出站投递的字节记账）、`PlayerSink::second_handle`（连接层的 `Outbound` 给出同一条队列的另一个写入端）。

| 要求 | 测试 |
|---|---|
| 判死、世界照常：等全部岛的控制台命令 / 玩家命令 / `/save-all` 做了；被它挡住的合并做了；出站队列丢了；它的玩家收到带原因的断开包、连接关了，从名单、票、跨岛途中表、第二出口里都拿掉了；别的玩家看到「离开了游戏」和 Tab 名单移除；线程池补了一条、活着的线程数不变；它的区块（强加载票还要）从上次存盘重新加载，存盘以后的改动丢了；关服照常、盘上是上次存盘的内容 | `world/island_death_tests.rs` 的 `a_stuck_island_is_declared_dead_and_the_world_goes_on` |
| 判死以后那条线程又回来了：交回的岛整个丢弃，它的玩家和改动都没被带回来，判死记录不变，回来的线程退出 | `a_dead_island_that_comes_back_is_discarded` |
| 家岛判死：当场换上空的家岛，时钟和按时的岛相同，控制台命令照常，控制台 `/stop` 关服 | `a_dead_home_island_is_replaced_by_an_empty_one` |
| 出站队列上限（条数、字节数各一遍）：上限以内活着，过了就判死，原因记成出站队列满 | `an_overflowing_outbound_queue_declares_the_island_dead_early` |
| 关服时没回来的岛按同一套判死，玩家收到关服原因 | `islands_still_away_at_shutdown_are_declared_dead` |
| 线程比岛少时，排在卡死的岛后面的岛不判死，补线程以后照常跑 | `islands_queued_behind_a_stuck_one_are_not_declared_dead` |
| 真线程卡死（烟雾） | `a_really_stuck_thread_is_declared_dead` |
| 线程池：只算开跑的、放弃以后补线程、补满 8 条以后不再补、线程全没了报告「没有线程」、被放弃的线程跑完交回带派出号 | `island_pool.rs` 的 `abandoned_threads_are_replaced_up_to_the_limit` |
| Director 的 `Event::Lost`：票还在时重新读盘、代数往上数、迟到回执不起作用；票没了时删记录 | `director/tests.rs` 的 `a_lost_chunk_is_read_again_while_its_ticket_stays`、`a_lost_chunk_without_a_ticket_is_forgotten` |
| `island_dead_seconds` 的读写和回落 | `config_files.rs` 的 `island_dead_seconds_round_trip_and_reach_server_config` |


---

## 6. 实施步骤

每步单独合并；前 7 步只有一个岛。第 1–5 步行为逐位一致；第 6、7 步在精确（齐步）模式下逐位一致。
「规模」是改动行数的粗估，含测试。

**缺省值（第 9 节第 7 条，2026-11-17）**：新模式默认开启。分离驱动（第 7 步的 `island_threads`）和多岛（第 10 步的 `islands`）**各自在那一步的验收通过后缺省就是开**，不等第 11 步；精确 / 齐步模式保留为配置项，供对拍和测试用。因此从第 6 步起：

- 所有要求逐位一致的测试、对拍（`mc-bamboo-vanilla` 的各子命令）、探针（`tools/probe.sh`、hy4 探针）**必须显式选精确模式**，不能依赖缺省值；第 6 步就把这个显式选择加上，第 7、10 步改缺省时这些入口不用再动。
- 第 6、7、10 步的验收都包含「**缺省配置下**全套测试和探针都过」，另外「显式精确模式下」的逐位一致照旧要过。

| 步 | 内容 | 改哪些文件 | 行为 | 怎么验证 | 规模 | 碰 Director |
|---|---|---|---|---|---|---|
| 0 | ✅ **已完成（2026-11-16）**：查清并修掉实体阶段的超线性。原因是 `drops.rs::pickup_for` 每名玩家每刻全表克隆 `EntityStore`（O(玩家数 × 实体数)），换成已有的空间索引，候选名单和 uid 升序逐项不变 | 实际只改 `mc-bamboo-game/src/drops.rs`（`pickup_for`）、`world.rs` 的一行测试模块声明、新增 `world/island_scale_tests.rs`；没碰 `mc-bamboo-blocks/src/entity/` / `hopper.rs` / `watch.rs` | 逐位不变 | 微基准 N=1–16 单价 2.20–2.25 µs 与 N 无关；`islands-K` 同轮：`entities` 每物品 3.18/2.98/4.59/6.29 → 2.89/1.99/2.55/2.13 µs，上限 8.78× → 6.09×；四项 oracle 0 不一致 / 0 fail、探针 719/719、3 个回归测试 + 改坏确认；见 `docs/performance-optimizations.md` 第 19 节 | 小 | 否 |
| 1 | ✅ **已完成（2026-11-17）**。**主控和岛分家（只搬字段）**：`World { master: Master, island: Island }`；`Master` 收 `global`、`host`、节拍、票中心、`director_tick`、存盘会话、压测钩子；`Island` 收 `region`、`entity_threads`。调用顺序一行不变 | `world.rs`、`world/*.rs`、`bench.rs`、`command/console.rs` | 逐位一致 | `cargo test --workspace`、`BAMBOO_TEST_LOADED=1`、全部 oracle、`tools/probe.sh --loaded`、`islands-1` / `spread-16` 同轮 A-B-A 在噪声内 | 中（400–700，机械） | 否 |
| 2 | ✅ **已完成（2026-11-17）**：`EntityIds`（`Arc<AtomicI32>`）在 `mc-bamboo-blocks/src/entity/store.rs`，`World::build` 建一个交给岛的实体表，`with_next_id` 仍给对拍用（各自一个新计数器）。**实体 ID 共享分配器**：每个 `World` 一个 `Arc<AtomicI32>`，从 `1 << 24` 起，`EntityStore` 不再自带计数器（不用全局静态量，免得并行跑的测试互相影响） | `mc-bamboo-blocks/src/entity/store.rs`、`entity/mod.rs`、`mc-bamboo-game/src/region.rs` | 逐位一致（一个岛时号的序列相同） | 同上；加「两张表交替分配不撞号」的单元测试 | 小（~150） | 否 |
| 3 | ✅ **已完成（2026-11-17）**：`RegionTick` 改成 `i64`、从 `GameTime` 起算，`run_block_ticks` / 划分阶段 / 剖析器计数 / `BenchWorld::game_time` 都读它；平移入口是 `Region::rebase_clock`，覆盖的字段见 5.1（核对时补了三行）。**岛的时钟**：`BlockTicks.now` 改由岛的时钟驱动，初值取 `GameTime`；去掉岛内对 `global.time()` 的 4 处读；给 5.1 表里的七类数据加 `rebase(delta)` | `world.rs`、`interaction.rs`、`region.rs`、`bench.rs`、`mc-bamboo-blocks` 的 `ticks.rs` / `level.rs` / `hopper.rs` / `cooking.rs` / `brewing.rs` / `campfire_entity.rs` / `sleep_clock.rs` / `block_entity.rs`、`lectern.rs`、`movement.rs` | 逐位一致 | 同上；每类一个「平移 d 后再跑 = 时钟本来就差 d 时跑」的随机测试，加改坏确认（故意漏平移一类要被抓到） | 中（~700） | 否 |
| 4 | ✅ **已完成（2026-11-17，`7cb7237f`）**。**入站按序号归并**：服务端给每条 `Inbound` 盖一个进程级递增序号；按玩家分队列（队列挂在 `Player` 上，跟着玩家走），非玩家消息进主控队列；世界每刻把主控队列和玩家队列按序号归并 | `mc-bamboo-server` 的 `connection/play.rs`、`players.rs`、`server.rs`、`console.rs`；游戏层 `inbound.rs`、`world.rs`、`player.rs` | 逐位一致（序号就是现在的通道顺序） | 同上；探针；加「两名玩家交错发包、序号归并后顺序和单通道相同」的测试 | 中（~500） | 否 |
| 5a | ✅ **已完成（2026-11-17，`632c9276`）**：核对结果和发布时机见 5.4。**`Global` 快照**：`GlobalView`（规则、天气、时间和时钟、边界、难度、出生点、名单的只读部分）每刻发布一次，岛内所有读 `Global` 的地方改读它 | `global.rs`、`weather.rs`、`gamerules.rs`、`world.rs`、`command/*` 的读路径、`region.rs` 的快照字段 | 逐位一致 | 同上 | 中（~800） | 否 |
| 5b | ✅ **已完成（2026-11-17，`482e8c34`）**：`global_port.rs`（`GlobalEffect` 八种、`GlobalPort::{Direct, Queued}`、交回 `hand_back` 在出站刷出之前）；命令动作分 `IslandFn` / `CommandFn` 两种签名，`command/class.rs` 是 4.4 的表并由测试核对 51 个顶层字面量；聊天、`secure_chat/deliver.rs`、延迟广播单岛时不写 `Global`，留给第 10 步。**效果消息和命令分类**：岛对 `Global` 的写变成 `GlobalEffect`；`GlobalPort` 有两种实现——「直接」（立刻应用，单岛和精确模式用）和「排队」（交回时应用）；计分板准则、闲置踢出、延迟广播、Tab 列表拆成「岛算、主控应用」；命令按 4.4 分类，全局类走 `GlobalPort` | `global.rs`、`command/*`（51 个顶层字面量里约 25 个）、`chat.rs`、`secure_chat/deliver.rs`、`scoreboard/`、`admin.rs`、`world.rs` | 逐位一致（「直接」实现） | 同上；单元测试里用「排队」实现跑一遍全部命令测试，只允许反馈晚到、内容不变 | 大（~1500，可再拆两次合并） | 否 |
| 6 | ✅ **已完成（2026-11-17）**：`island.rs`（`Island`、`ChunkMailbox`、`IslandDrive::{Lockstep, Detached}`、`SavePlan` / `SaveReport`），`RegionMessage` 的交付 / 收回 / 换档和 `Event::Delivered` 带岛编号（`HOME_REGION = 0`），宿主只往按岛分开的邮筒投信、不再拿 `Region`；出站缓冲加「主控执行期间先进岛的出站信箱」（第 5b 步留下的全局类 / 控制台命令）；`WorldConfig` / `ServerConfig` 加 `island_drive`，缺省齐步，`BAMBOO_ISLAND_DRIVE` 环境变量可改。实测见表下「第 6 步的实测」。**岛的停放 / 运行所有权和区块信箱**：`Island: Send`；Director 的 `ToRegion` 改为进岛的信箱（带目标岛编号），宿主不再在 `pump` 里直接拿 `&mut Region`；存盘快照改成「主控出名单、岛编码交回」；宿主记的子项改记主控的剖析器。两种驱动：**齐步**（岛借给主控，信箱在现在的同一个时点当场应用，精确模式；这一步仍是缺省）和**分离**（信箱在岛下一刻开头应用）。所有要求逐位一致的测试、对拍、探针在这一步改成显式选齐步 | `director_host.rs` 的 `pump` / `flush_region_mail_into` / `region_message` / `poll_io` / `save_loaded_dirty` / `snapshot_all_dirty` / `shutdown`；`mc-bamboo-world/src/director/state.rs` 的 `RegionMessage`（加岛编号）；`world.rs`、`region/column.rs`、`profiler.rs`；测试、`mc-bamboo-vanilla`、`tools/probe.sh` 的模式选择 | 齐步：逐位一致；分离：交付晚一刻 | 显式齐步跑全部测试和对拍；缺省配置下全套测试和探针都过；分离模式跑 `BAMBOO_TEST_LOADED` 测试，按「交付晚一刻」调整的少数断言单独列出；`inline_and_pool_produce_identical_worlds` 两种驱动都过 | 大（~1000） | **是**（宿主的邮件路径、`RegionMessage`） |
| 7 | ✅ **已完成（2026-11-17）**：新 `island_pool.rs`（`IslandPool`：常驻线程 `bamboo-island-N`、每条 64 MiB 栈、岛尽量回到上次的线程、`catch_unwind` 把 panic 连同岛交回）；`World.island` 改成 `IslandSlot`（`Box<Island>`，派出时整个拿走、主控这时只拿得到自己的状态）；分离驱动的一刻分三段：① 岛停放：收上一刻的信、主控收包、边界 / 天气 / 时间；② 岛在 tick 线程上跑（光照到发区块，最后照名单编存盘快照），主控同时推进 Director（只投信）；③ 岛交回：回执和排队的全局改动、延迟广播、刷出站缓冲、下一份存盘名单、`/save-all`、关服。齐步（`island_threads = 0`）照原顺序内联、一行不差。岛的 panic 在主控线程上 `resume_unwind`，走世界线程原来的崩溃路径；tick 线程全没了也当崩溃；关服请求到达时岛还在跑，再等 10 秒不回来就不等了（全局状态照常写盘、放锁、列出存不下来的区块）。剖析器加 `master_busy` / `island_busy` / `island_handoff`。`bamboo.toml` 的 `island_threads` 取代第 6 步的 `island_drive`，`BAMBOO_ISLAND_THREADS` 取代 `BAMBOO_ISLAND_DRIVE`（盖过文件和缺省、不写回文件），桌面端设置页同步加一项；**验收后缺省改成 1**。实测见表下「第 7 步的实测」。**tick 线程池和调度（仍一个岛）**：主控线程（20 TPS，`Global` + Director）+ tick 线程池；岛按截止时间派发、跑完交回；分离驱动下主控和岛并行；`bamboo.toml` 加 `island_threads`（0 = 齐步、内联）。**验收通过后缺省改成 ≥ 1（分离驱动）**，具体值按测量定。总设计稿第 12 节第 3 条（等子任务的线程只能帮子任务）这一步不涉及，岛内还没有子任务 | 新 `island_pool.rs`、`world.rs`、`island.rs`、`director_host.rs`（关服拆出不带岛的一条）、`profiler.rs`、`mc-bamboo-server/src/server.rs`、`config.rs`、`config_files.rs`、桌面端设置、`tools/probe.sh`、`mc-bamboo-vanilla` 两处显式齐步、`docs/configuration.md` | `island_threads = 0`：逐位一致；缺省（分离）：同第 6 步分离模式，另有两处同一刻内的先后变化（准则写计分板、延迟广播排到岛这一刻的包后面，同一次刷出） | 显式 `island_threads = 0` 跑全部测试和对拍；**缺省配置下全套测试和探针都过**；量「主控 ↔ 岛交接」每刻的额外耗时（目标 < 50 µs）；`islands-1` / `normal-*` 打开 / 关闭同轮对比 | 中（实际 ~1800，含测试） | 否 |
| 8 | ✅ **已完成（2026-11-17）**。**分区器，只算不用**：主控按 3.1 维护 section 计数和岛的划分、待合并 / 待拆分，统计岛数、大小、每秒合并 / 拆分次数，断言不变量；不真的拆（运行时行为不变） | 新 `island_partition.rs` / `island_partition_stats.rs` / `world/island_partition_tests.rs`；`director_host.rs` 的 `pump`（把 `LevelChange` 和 owner 事件喂给分区器）；`mc-bamboo-world/src/director/state.rs`（`classify` 的结果对外暴露）；`profiler.rs`、`lib.rs`、`world.rs` 一行模块声明、`run-heavy.sh` 的 `ISLANDS` | 不变 | `cargo fmt` / `clippy --workspace --all-targets` 0 警告；`cargo test -p mc-bamboo-game -p mc-bamboo-world` 与 `BAMBOO_TEST_LOADED=1` 全过；`ticket-oracle` 400 场景 0 不一致、`chunk-content` 139/139、`oracle java` 10114 例 0 fail、hy4 探针 719/719；随机玩家 / 随机票 5 种子 × 400 刻逐刻断言不变量、增量 == 全量、漏合并改坏确认、拆分迟滞 200 刻与取消；`=2` 的正式 `World::tick` 全量对照不报错；7 场景统计见 `docs/profiling.md` 第 15 节：`islands-K` 稳态正好 K 个岛（25 / 36 个 section）、合并 / 拆分都是 0 / 秒，`island_partition_ns` p50 0.2–1.1 µs、合计 mean 0.29–21.2 µs/刻，`=2` 全量对照 0.19–0.24 ms/刻；3 轮 A-B-A 中位数 `islands-1` 0.851、`normal-20-walk` 1.005，在噪声内 | 中（~800） | **是** |
| 9 | ✅ **已完成（2026-11-17）**：新 `region/island_split.rs`（`Region::split_off_island(chunks, players, random)` / `absorb_island(other, delta)`、`IslandPart`、`IslandRandom`），`Island::split_off_island` / `absorb_island` 再分区块信箱、存盘名单和报告；每一类怎么拆、怎么并、要不要平移见 3.3「第 9 步做完以后」，随机源的待定事项见 3.3「岛的随机源」；`rebase_clock` 有了正式调用者，去掉 `expect(dead_code)`。实测见表下「第 9 步的实测」。**岛的拆合（离线）**：`Region::split_off_island(chunks, players)` / `absorb_island(other, delta)`，补齐 3.3 表里缺的零件；还不在运行时调用 | 实际：`region/island_split.rs`（新）、`region.rs`、`island.rs`、`mc-bamboo-world` 的 `store.rs` / `light/{mod,level,storage}.rs`、`mc-bamboo-blocks` 的 `entity/store.rs` / `ticks.rs` / `block_entity.rs` / `block_entity/watch.rs` / `level.rs`、`tick_levels.rs`、`entity_tracking.rs`、`entity_sync.rs`、`player_grid.rs`、`links.rs`、`lectern.rs`、`chunk_encoding/cache.rs`、`region/dirty.rs`、`region/partition.rs`、`profiler.rs`、新测试 `world/island_split_tests.rs`；没动 `region/unit.rs`（单元拆合原样保留，岛的拆合另起一套入口） | 不变（运行时不调） | 拆了再合的内容指纹（方块、方块实体、计划刻含顺序、实体去掉网络 ID、容器、追踪配对）逐位相同；平移和不平移的对照；微基准：1000 个区块的拆 / 合耗时（目标 < 5 ms） | 大（实际 ~3400，含测试） | 否 |
| 10 | ✅ **已完成（2026-11-18）**：a、b、c 段（混合驱动 5.5、判死 5.6、整个世界的命令 4.5）和 d 段（测量、**缺省打开**：`islands = true`，`island_threads` 缺省改成逻辑核数的一半、夹在 2 到 8 之间）。实测见表下「第 10 步的实测」和 `docs/profiling.md` 第 16 节。 **多岛上线（验收后缺省开）**：分区器驱动真实的拆合；交付按岛路由、合并后再交付；进服 / 离开 / 跨岛 `/tp` 走离境和到达；聊天、全局帧、跨岛命令扇出；`bamboo.toml` 加 `islands`，**这一步验收通过后缺省改成 `true`**，`islands = false` 保留给对拍和测试 | `world.rs`、`director_host.rs`、`island_partition.rs`、`island_pool.rs`、`command/teleport.rs`、`secure_chat/deliver.rs`、`chat.rs`、`command/*`、`docs/configuration.md` | 打开时：第 13 节差异清单新增的几条 | 第 6.2 节的多岛测试；**缺省配置（多岛开）下全套测试和探针都过**，显式精确模式下逐位一致照旧；`islands-K` 和第 14 节基线对比 | 大（~1500） | **是**（`Deliver` 的目标岛） |
| 11 | ✅ **已完成（2026-11-18）**：端到端服务端测试跟着进程选的配置跑（缺省多岛、`BAMBOO_ISLANDS=0 BAMBOO_ISLAND_THREADS=0` 精确），新增相距很远的玩家的端到端测试；上一段为多岛放宽的两条测试收紧到「只有真的跨岛的那一步多给一刻」；新场景 `islands-roam`（6 个营地、40 名飞来飞去、断线重连、聊天、发命令的假玩家，控制台定时 `/tp`、`/setblock` 等）和 `run-long.sh` / `summarize-long.py` / `compare-roam.sh`；release 构建在 `BAMBOO_PROFILE_ISLANDS=2` 时也断言多岛不变量；修了长时间压测撞出的两个问题（人多的大岛永远拆不开；跨岛搬人 / 搬实体不等回执交回导致 panic）；`islands-1` 的慢态查清和多岛无关；迟滞参数和 `island_threads` 的缺省按数据不改。实测见表下「第 11 步的实测」和 `docs/profiling.md` 第 17 节。**长时间压力验收和调参**：长时间压力、合并拆分频率和等待时间（总设计稿 17.2）、分区器迟滞参数和 `island_threads` 的缺省值按测量调整、把差异写进第 13 节。缺省值已在第 7、10 步改过，这一步不再改开关 | 实际：`island_partition.rs`（取消规则、调参用的环境变量）、`world/island_runtime.rs`（搬人 / 搬实体等回执、release 下的不变量断言）、`world.rs`、`director_host.rs`、`chunk_tracking.rs`、`command/teleport.rs`（注释）、测试（`island_partition.rs`、`world/island_hybrid_tests.rs`、`world/tests.rs`、`interaction/tests.rs`、`chunk_encoding/cache/tests.rs`、`mc-bamboo-server/tests/`）、`tools/mc-bamboo-loadtest`、文档 | 打开时：第 13 节第 11 条第 ⑪ 项 | 见 6.2；本步验收见表下 | 中 | 否 |
| 12 | ✅ **已完成（2026-11-19）**：可重复的规模基准 + 分段计时（`world/island_split_bench.rs`）；`pos_map.rs` 按区块索引、实体 / 方块实体 / 红石的 `by_chunk`、`split_parts` 按 section 枚举、高度图 / 光照柱装箱与便宜哈希、`TickLevels` 批量集合拆合、去掉只测试读的有序副本；`island_world_command` 指标；`TickQueue` 批量重建；修掉「玩家跟踪着别的岛的区块」；主控区块交付只调研（`docs/profiling.md` 第 18 节）。实测见本节「第 12 步的实测」 | `pos_map.rs`、`region/island_split.rs`、`world/island_runtime.rs`、`world/island_split_bench.rs`、`world/island_runtime_tests.rs`、`island.rs`、`profiler.rs`、`tick_levels.rs`、`mc-bamboo-blocks` 的 `ticks.rs` / `block_entity.rs` / `entity/store.rs` / `level.rs`、`mc-bamboo-world` 的 `chunk.rs` / `light/storage.rs` / `store.rs`、`summarize-long.py`、文档 | 齐步 / 精确逐位一致；多岛下修了拆分分人口径（按视野中心而非瞬时位置） | 见本节「第 12 步的实测」；改坏确认：7 类索引各漏一项、23 类 `IslandPart` 漏搬、计划刻队列两条路径逐条对照 + 成员判定恒假、3 条不变量回归测试各带改坏钩子 | 中 | 否 |

**第 1–3 步的实测（2026-11-17）**：6.1 的验收全过（`cargo test --workspace` + `BAMBOO_TEST_LOADED=1` 共 4313 个测试 0 失败，11 个对拍 0 不一致，`oracle java` 两种配置 10114 / 0 fail，hy4 探针和 `--loaded` 两遍共 5 次 719/719）。性能同轮 A-B-A（第 0 步合并点对第 3 步末），每场景 5 轮、每次 20 秒，逐轮 `tick_total` 均值比的中位数：`islands-1` 0.904、`spread-16` 1.018、`normal-20-walk` 1.022；同机 A/A 对照（`islands-1`）0.956，单轮范围 0.84–1.07，三个场景都在噪声内。微基准 7 轮 A-B 交替：`cache_bench`（关缓存）0.994；`ticks_bench` 总中位数 1.010（rolling 1.006 / 1.018 / 1.034），只改了计划刻热路径上「最近排刻时刻」的编码，单独对照这一处是中性的，剩下的差别只出现在测试二进制里（第 3 步往同一个测试二进制加了不少测试代码），正式二进制的 `cache_bench` 没有。

**第 4–5b 步的实测（2026-11-17）**：按压缩验收每步跑 `fmt --check`、`clippy --workspace --all-targets` 0 警告、`cargo test -p mc-bamboo-game`（第 4 步另加 `-p mc-bamboo-server`）和 `BAMBOO_TEST_LOADED=1` 各 978–979 个 0 失败、`entity-oracle` / `move-oracle` / `menu` 0 不一致、`oracle java --weather clear` 10114 / 0 fail、hy4 探针 719/719；第 4 步的交错发包测试做了改坏确认（去掉按序号排序就失败），第 5b 步的分类测试也做了（把 `setworldspawn` 改注册成本岛类就失败）。**排队实现**：`BAMBOO_TEST_GLOBAL_PORT=queued cargo test -p mc-bamboo-game --lib` 979 个里 2 个不同，都是同一件事：离开时「离开了游戏」从实体移除包之前挪到之后（`leave_tells_the_others_in_order`、`entity_sync::tests::leaving_while_watched_removes_the_entity_before_the_tab_entry`，包的内容不变）。另做了一次只用于对照的试验：把交回挪到出站刷出之后（模拟多岛时主控的帧经信箱晚一刻），24 个测试不同，全是「反馈、Tab 名单、计分板 / 队伍 / Boss 栏的包在发令的那一刻还没到」，没有内容差别。性能同轮 A-B-A（第 3 步合并点 `45ec5a2b` 对第 5b 步末），3 轮、每次 20 秒，逐轮 `tick_total` 均值比的中位数：`islands-1` 0.982、`normal-20-walk` 1.099；同机同时段 A/A 对照（`normal-20-walk`）3 轮 0.755 / 1.523 / 0.773，机器负载 22–58，两个场景都在噪声内，但这一轮的噪声比第 1–3 步那次大得多。

**第 6 步的实测（2026-11-17）**：合并点是 `main`（含第 8 步分区器，`4721ce9b`），合并时分区器挂在 `pump` 上的两处增量记账原样保留，每刻收尾的 `finish_island_tick` 从宿主的 `tick` 挪到 `World` 里调（宿主不再拿 `Region`，统计写进岛的剖析器）。`fmt --check`、`clippy --workspace --all-targets` 0 警告、`check -p mc-bamboo-vanilla --no-default-features` 0 警告；`cargo test -p mc-bamboo-game -p mc-bamboo-world -p mc-bamboo-server` 全过（game 1002 个）；`BAMBOO_TEST_LOADED=1` 显式齐步 1002 / 0 失败；**分离驱动**下 `BAMBOO_TEST_LOADED=1` 1002 / 0 失败（有一次跑里 `worldgen::tests::in_flight_terrain_is_computed_once_and_shared` 失败，是进程级地形缓存和并行测试互相驱逐，和驱动无关，单独重跑和整套重跑都过）；`BAMBOO_TEST_GLOBAL_PORT=queued` 仍是第 5b 步那 2 个不同、没有多；`inline_and_pool_produce_identical_worlds` 改成齐步 / 分离 × 内联 / 4 线程，四份盘上字节两两相同。对拍（全部显式齐步）`ticket-oracle` 400 场景 0 不一致、`chunk-content` 139、`storage` 3887、`saved-data` 通过、`entity-oracle` 31 例 709 步 0 不一致、`machine` 0 不一致、`oracle java --weather clear` 10114 / 0 fail；hy4 探针 719/719，`tools/probe.sh --loaded` 两遍 719/719、三项区块顺序判据都过、两次正常关服、`world-dir` 通过。**分离模式按「交付晚一刻」调整的断言**（齐步下全是空操作）：测试脚手架 `receive_all_chunks` 等到邮筒空、`director_mail` 把邮筒里的信算进积压、脚下 3×3 的检查把「已投进邮筒 / 已收进信箱、下一刻豁免预算交付」算作到位（`loaded_tests::assert_footprints_loaded`、`fuzz::check_footprints`）、`assert_tick_sets` 在邮筒里还有换档时不和票表比；逐条加一刻的 11 个：`two_players_watching_one_chunk_get_the_same_shared_frame`、`an_oversized_chunk_kicks_its_requester_without_caching_an_empty_frame`、`clicks_before_the_teleport_is_confirmed_change_nothing`、`a_chunk_waiting_for_reclaim_stops_ticking_as_soon_as_its_ticket_goes`、`teleport_lands_on_a_loaded_footprint_and_the_view_follows`、`a_saved_world_delivers_the_nearest_chunk_first`、`join_writes_the_ten_steps_in_order_in_one_tick`、`first_batch_is_exactly_the_three_by_three_around_the_spawn`、`no_more_chunks_without_an_acknowledgement`、`walking_before_the_chunks_arrived_drops_them_without_forgetting`、`save_all_sends_success_after_handoff`（`/save-all` 等岛交回再过栅栏，成功消息晚一刻）；`save_and_reopen_resumes_game_time_day_time_and_scheduled_ticks` 的比较基准挪一刻（区块不在岛上时计划刻不走，相对到点时刻从交付那刻算）。全部只是时序，包的内容、顺序和盘上字节都不变。另加 3 个驱动测试（分离的信件等下一刻、分离存盘照名单晚一刻编码、分离 `/save-all` 并进未编码的名单）和出站信箱的逐字节对照测试。性能同轮 A-B-A，3 轮、每次 20 秒，逐轮 `tick_total` 均值比：合并 `main` 之前对第 4–5b 步合并点 `26587d82`，`islands-1` 1.008 / 0.991 / 0.980、`normal-20-walk` 1.013 / 1.042 / 0.938（负载 2–6）；合并之后对 `main`，`islands-1` 1.118 / 0.947 / 1.013、`normal-20-walk` 1.142 / 0.960 / 0.985，同时段 A/A（`islands-1`，`main` 对 `main`）0.969 / 0.874 / 0.656（负载 4–11），都在噪声内；**分离对齐步**（同一二进制、只换环境变量）`islands-1` 0.993 / 1.029 / 1.020、`normal-20-walk` 0.950 / 1.049 / 0.957，也在噪声内（这一步分离驱动仍在同一条线程上，只改了收信的时点）。

**第 7 步的实测（2026-11-17）**：`fmt --check`、`clippy --workspace --all-targets` 0 警告、`check -p mc-bamboo-vanilla --no-default-features` 0 警告；`cargo test -p mc-bamboo-game -p mc-bamboo-world -p mc-bamboo-server` 缺省配置（分离、1 条 tick 线程）全过（game 1009 个）；`BAMBOO_TEST_LOADED=1` 缺省配置和显式 `BAMBOO_ISLAND_THREADS=0` 各 1009 / 0 失败；`BAMBOO_TEST_GLOBAL_PORT=queued` 仍是第 5b 步那 2 个不同。**第 6 步按「交付晚一刻」调整过的断言这一步一条都不用再改**：分离驱动的时点（收信在收包之前、`/save-all` 等交回）原样保留，只是岛的一刻挪到了 tick 线程上。新测试 7 个（`world/tests/island_pool_tests.rs`，各带 120 秒超时，连跑 20 遍 20 过）：岛真的在 `bamboo-island-0` 上跑、三项耗时每刻都记；没有区块信件的场景里线程数 0 / 1 / 3 玩家收到的字节逐位相同（齐步 = 分离）；岛 panic 在世界线程上原样抛出、岛交回；岛卡住时没有关服请求就一直等、收到后等够超时（测试里调成 300 ms）就放弃，`level.dat` 写出且锁放掉（同目录立刻重开、游戏时间接得上）；`/stop` 两种驱动、分离的 `/save-all` 存下的都是最后一刻沙子掉下去之后的区块（直接读区域文件，不起世界），改坏确认：把 `/stop` 挪到岛的一刻之前、去掉 `/save-all` 的推迟都会被抓到。`inline_and_pool_produce_identical_worlds` 的分离那两份现在真在 tick 线程上跑，四份盘上字节仍两两相同。对拍（全部显式齐步；跑的时候不设环境变量，确认入口自己选了齐步）`ticket-oracle` 400 场景 4364 步 0 不一致、`chunk-content` 139、`storage` 3887、`saved-data` 通过、`entity-oracle` 31 例 709 步 0 不一致、`machine` 10 轮 1070 刻 0 不一致、`oracle java --weather clear` 10114 例 9823 过 / 0 fail / 291 排除；hy4 探针 719/719；`tools/probe.sh --loaded` 齐步一遍、**缺省配置（分离）一遍**（`PROBE_ISLAND_THREADS=default`），各两次 719/719、三项区块顺序判据都过、两次正常关服、`world-dir` 通过，分离那遍没有只差时序的项。顺手修了 `worldgen::tests::in_flight_terrain_is_computed_once_and_shared` 的偶发失败：原来读分片里的 `computed_by`，会被别的测试清缓存、或者填满缓存时淘汰掉；改成只数测试种子的计算次数（测试种子只有拿着 `TEST_CACHE_LOCK` 的并发测试用），两个会清缓存的测试也拿这把锁，断言仍是「恰好算一次」。

性能（release，`tools/mc-bamboo-loadtest/compare-island-threads.sh`，同一二进制只换 `BAMBOO_ISLAND_THREADS`，A = 0 齐步、B = 1 分离，3 轮 A-B-A、每次 20 秒，机器负载 3–14）：**交接**（`island_handoff`，派出到线程开跑 + 岛跑完到主控接着干活）分离那遍每刻 mean 31–48 µs、p50 29–37 µs、p95 49–74 µs，负载低的一轮 mean 14–21 µs，平均达到 < 50 µs 的目标（p95 在负载高时略超）；背靠背不睡的空世界里只多 6.4 µs / 刻（两边线程都还没睡下，不用唤醒），所以实际开销几乎全是线程从睡眠里被唤醒两次。逐轮 `tick_total` 均值比 B / A：`islands-1` 0.975 / 0.916 / 0.948、`normal-20-walk` 0.920 / 0.364 / 0.997（第 2 轮两次 A 差了 40%，是噪声）、`spread-16` 1.039 / 0.988 / 0.912；同时段 A/A（`islands-1`，两边都是 1）1.173 / 0.927 / 0.489，都在噪声内。**两条线程各自每刻的耗时**（分离那遍的 mean）：`islands-1` 主控 0.10–0.58 ms、岛 1.65–5.56 ms；`spread-16` 主控 0.39–0.44 ms、岛 6.28–6.85 ms；`normal-20-walk` 主控 1.03–1.38 ms、岛 0.38–1.14 ms。**整刻余量**：只有一个岛时整刻 ≈ 主控的串行段（收信、收包、天气时间、交回后的刷出和存盘编排）+ max(岛, 主控推进 Director) + 交接；和岛并行的只有 Director 的每刻推进（`delivery`，几到几十 µs），所以 `islands-1` / `spread-16` 这种岛占整刻 85–92% 的场景余量基本不变（多 30–40 µs 交接，省下一段很短的 Director 推进）。`normal-20-walk` 里主控最重的是收 IO / 计算池结果后的 Director pump（`director_events` 约 4 ms / 刻，记在 `inbox` 里），它在派发之前串行，这一步没有挪进并行段：挪进去要把「收回执」和「pump」拆开，并且会让 Director 先处理这一刻的收包、后处理上一刻的计算结果，事件先后变了，留到第 10 步和多岛一起做。缺省线程数定为 1：一个岛一刻只用得上一条线程，多给的线程闲着。

**第 8 步的实测（2026-11-17）**：验收结果和 7 个场景的岛数 / 大小 / 合并拆分
频率 / 分区器耗时写在第 6 节表内，完整数字与口径见 `docs/profiling.md` 第 15 节。
稳态布局里合并 / 拆分都是 0 次，所以「迟滞参数在真实玩家轨迹上合不合适」这个问题
还没答，留给第 11 步的长时间压力；模糊测试（随机移动玩家 / 随机挂票）和 `=2`
的正式 `World::tick` 全量对照覆盖的是分区器自身的不变量和增量正确性。

**第 9 步的实测（2026-11-17）**：`fmt --check`、`clippy --workspace --all-targets` 0 警告；`cargo test -p mc-bamboo-game -p mc-bamboo-world -p mc-bamboo-blocks` 全过（game 1013 个 + 集成 11 个、blocks 576 个、world 169 个）；`BAMBOO_TEST_LOADED=1` 显式 `BAMBOO_ISLAND_THREADS=0` 和缺省配置各 1013 / 0 失败；`entity-oracle` 31 例 709 步 0 不一致、`machine` 10 轮 1070 刻 0 不一致、`oracle java --weather clear` 10114 例 9823 过 / 0 fail / 291 排除；hy4 探针 719/719、正常关服、`world-dir` 通过。**离线测试**（`world/island_split_tests.rs`。场景：三组相隔 24–27 个区块的内容，每组一到两名玩家、漏斗链、在烧的熔炉、互相盯着的侦测器、流动的水、掉落的沙子、地上的物品、讲台、命令方块、带组件的箱子、红石记忆、等着重查的容器、打开的菜单、待发的讲台格子、没确认的传送；`randomTickSpeed = 0`，机器不取随机数；一刻用分离驱动在 tick 线程上跑的同一段 `run_detached_island`）：① 拆了马上合回来：4 个种子 × 30 刻里随机 3 个时刻、随机的组，和从没拆过的世界逐位相同（含网络 ID、版本号、跨组的先后），之后每刻的指纹和每名玩家收到的字节也逐位相同；② 拆开、两半各自跑 5–34 刻再合回来（中途两边各新放一个漏斗、在拆分前三条远期刻的同一（时刻、优先级）上各排三条，逼出 ordinal 撞号和顺序号交错）：4 个种子，合并那一刻和之后 20 刻每组的内容逐刻等于从没拆过（实体不比网络 ID 和由它派生的随机源，不比跨组的先后）；③ 合并时两边时钟差 3 / 17 刻，结果等于时钟相同；④ **改坏确认**：漏平移 7 类里任何一类（岛的时钟、计划刻、红石火把记录、方块实体、容器重查、讲台待发、传送确认）都被抓到；拆分时漏搬 23 类 `IslandPart` 里任何一类，按位置 / 按玩家的核对都报出那一类；岛这一层的区块信箱、存盘名单、存盘报告拆完手动塞回原岛，也都报出来。各张表自己的单元测试另测了按 uid / 入队序号保序、子索引一致、位置表指向压紧后的下标（原来的单元拆分漏了这一步，顺手修了）。**微基准**（`island_split_and_merge_bench`，release：2000 个已加载区块拆走 1000 个再合回，每个区块有改过的方块、4 条计划刻、一个漏斗方块实体、两个容器、一个地上的物品；每遍 7 轮取中位数，跑 7 遍）：拆 3.7–4.2 ms（单轮最大 6.4 ms，是每遍的第一轮）、合 1.7–1.9 ms，中位数达到 < 5 ms 的目标。拆的耗时大头：区块表 ≈ 1.1 ms、计划刻 ≈ 0.8 ms、方块实体和红石 ≈ 0.65 ms、实体 ≈ 0.4 ms、容器 ≈ 0.3 ms、`TickLevels` ≈ 0.25 ms；区块表和光照按要搬的个数预留容量省了约 15%（4.7–4.9 → 3.9–4.2 ms）。按位置的几张 `BTreeMap`（容器、组件、命令方块等）拆的时候要扫整张表，耗时和岛的总大小成正比、不只和拆走的部分成正比；拆分本来就有 200 刻迟滞，先不改。性能同轮 A-B-A（`main` 合并点 `a8d5cbfa` 对第 9 步末，缺省配置，3 轮、每次 20 秒，逐轮 `tick_total` 均值比 B / A）：`islands-1` 0.847 / 0.997 / 1.036、`normal-20-walk` 1.025 / 1.019 / 0.991，负载 3–14，在噪声内（运行时没有调用拆合）。

**第 10 步 d 段的实测（2026-11-18）**：测量的数字、口径和三个问题的结论在 `docs/profiling.md` 第 16 节，这里只记结论、缺省值和验收。

- **先补的盲点**：混合驱动下主控自己的剖析器就是打报告的那份（以前家岛落后时主控这一段记进一份不进报告的备用剖析器），各岛的样本交回时并进来、每个岛一行；交接按岛记两半（派出到开跑 + 主控在等时岛跑完到主控接着干活），全部线程都忙时的排队另记 `island_queue_wait`；整个世界命令的拼 / 拆记 `island_unify` / `island_divide`。压测场景的假玩家以前**从没被送到各组**（控制台的 `/tp <玩家> <坐标>` 要求来源是玩家，报 `permissions.requires.player`），`islands-K` 一直是全部玩家在第 0 组；改成压测钩子直接放置（`command::place_player`，和 `/tp` 同一段移动）。
- **压测里发现并修掉的一个真问题**：混合驱动下岛在一刻开头收信（信箱里攒着的盒子不受扣信影响，照样交付），回执要到这一刻收尾才交回；这期间收包阶段（进服挂票）触发的照做拆合会拆这个岛，撞上「交回还没处理完就拆岛」的断言，世界线程 panic（`islands-8`、8 条线程、假玩家进服时）。现在回执没交回的岛算「还不能拆合」，留到这一刻收尾那次照做；新测试用每刻只交付一个区块的预算复现，修前 panic、修后过。
- **结论**：一个岛时多岛模式的记账每刻约 10 µs，压测里看不出退化（逐轮的大幅波动是整台机器的快慢状态，多岛关着时也有）；分散时 4 条线程把 `islands-4/8/16` 的每刻均值降到多岛关着时的 0.35 / 0.54 / 0.23 倍，`islands-16` 从 17 TPS 回到 20 TPS；重岛只拖慢自己，前提是 tick 线程不少于 2 条（1 条时四个岛一起掉）。拼 + 拆每 1000 个已加载区块约 6.5 ms，和第 10 步 c 段的估计一致；拆合单次 1–5 ms；正常负载下判死 0 次。
- **缺省值**：`islands = true`；`island_threads` = 逻辑核数的一半，夹在 2 到 8 之间（`recommended_island_threads`，第一次启动时写进 `bamboo.toml`），理由见 `docs/configuration.md`「岛的 tick 线程」。
- **翻缺省以后的入口**（凡要求逐位一致的都显式选精确模式）：`mc-bamboo-vanilla` 的 `online.rs`、`feature_merge.rs`，`mc-bamboo-game` 的集成测试 `chat_log.rs`、`text_commands.rs`，`tools/probe.sh` 原来就显式选了；`mc-bamboo-server` 端到端测试的 `TestServer::start` 原来只设了 `island_threads = 0`、没关多岛，补上 `islands = false`；`tools/crash-test.sh`（跑探针）缺省显式选精确模式；`compare-island-threads.sh`、`run-heavy.sh` 量的是一个岛，显式关多岛。
- **缺省配置下失败过的测试，逐条原因**：都不是多岛的问题，是测试只看家岛或者测的就是一个岛的布局。第一类，测试辅助只看家岛（多岛时远处的区块和走远的玩家在别的岛上）：`ensure_loaded`、`player`、`move_to_position`、`assert_tick_sets`、区块缓存的检查改成按岛找，测试仍在多岛下跑（`a_stuck_island_is_left_behind_and_the_others_are_saved`、`shutdown_with_a_pending_split_or_merge_saves_every_island` 重开存档那段，`tick_sets_follow_ticket_levels_through_random_player_actions`，`the_cache_forgets_chunks_nobody_tracks`）。第二类，走远再走回来是跨岛传送、晚一刻落地（已列的差异）：`edited_chunk_is_resent_with_the_edit`、`a_chunk_sent_again_has_the_edit_and_the_block_entity` 改成最多等 3 刻。第三类，测的就是一个岛的布局，改成显式一个岛：`the_pump_feeds_the_partitioner_every_tick_without_changing_behaviour`（第 8 步只统计的分区器，会换掉多岛时活的分区器）、`teleport_lands_on_a_loaded_footprint_and_the_view_follows`（看家岛信箱的计数；多岛另加 `a_far_teleport_lands_on_its_own_island_a_tick_later`）、`profiler_charges_every_phase_once_per_tick`、`early_return_from_inbox_still_finishes_the_tick_timing`（一个岛时打报告的剖析器跟着家岛；混合驱动另有 `profiling_covers_every_master_tick_and_every_island_tick`）。
- **验收**：`fmt --check`、`clippy --workspace --all-targets` 0 警告、`check -p mc-bamboo-vanilla --no-default-features` 0 警告；`cargo test -p mc-bamboo-game -p mc-bamboo-world -p mc-bamboo-server -p mc-bamboo-blocks` **缺省配置（多岛开、7 条线程）**和**显式精确模式**（`BAMBOO_ISLANDS=0 BAMBOO_ISLAND_THREADS=0`）各 2178 个 0 失败（game 1080、blocks 583、world 173、server 98 + 集成）；`BAMBOO_TEST_LOADED=1 cargo test -p mc-bamboo-game` 两种配置各 1091 个 0 失败；hy4 探针**缺省配置**（`PROBE_ISLANDS=default PROBE_ISLAND_THREADS=default`，临时目录的 `bamboo.toml` 确认是 `islands = true`、`island_threads = 7`）两次 728/728、`--loaded` 一遍 728/728、三项区块顺序判据都过；显式精确模式一遍 728/728；每次正常关服、`world-dir` 通过。`entity-oracle` 31 例 709 步 0 不一致。别的对拍这一段没有重跑：它们都显式选精确模式，这一段在精确模式的路径上只改了剖析器的记账和报告头（不进对拍比较的内容）。

**缺省打开以后仍然存在的已知限制**（和多岛有关的，以及和多岛无关但用户看得见的；2026-11-18 第 11 步按 `main` 的现状更新，划掉的已经不是限制）：

1. ~~控制台用不了要来源位置的命令：`/setblock`、`/fill`、`/clone`、`/summon`、`/tp <玩家> <坐标>` 等报 `permissions.requires.player`~~。`main` 上控制台的坐标按出生点解析（和官方一样），这些命令控制台都能用。
2. ~~`/kill`、`/execute`~~、`/data` 还没有；~~`@e` 只选得到玩家~~；命令方块不执行命令。`/kill`、`/execute` 和选中非玩家实体的 `@e` 已经在 `main` 上，按 4.5 的范围表走主控；还没有的是 `/data` 和命令方块执行命令。
3. 只有主世界一个维度。
4. 一个岛落后时，所有玩家命令、控制台命令、改规则包、`/save-all` 都等它回来才执行（5.5），别处发的命令跟着晚。
5. ~~要整个世界的命令…每 1000 个已加载区块约 6.5 ms / 最长 125 / 248 ms~~。第 12 步把代价压到「只和搬动的内容成正比」（微基准 `docs/profiling.md` 18.2：4 岛 × 4900 dense 拼 / 拆 39 / 90 → 21 / 49 ms，sparse 24 / 46 → 6.8 / 13.2 ms；真实 3 分钟压测拼 / 拆 mean 1.37 / 1.39 ms）。**仍然是限制**：4.5 的范围语义没改，一次命令仍要把全部岛的 `Region` 搬两遍，dense 上界仍 ≈ 70 ms（目标 20 ms），再往下要改成只读视图或缩小命令范围（18.4）。
6. 判死丢掉那一片上次存盘之后的改动（5.6）；正常负载下没有触发过，第 11 步一小时的长时间压力里也是 0 次。
7. ~~分区器的迟滞参数（4×4 网格、2 / 4 / 200 刻）只在 `islands-shuttle` 这种规则的进出上量过，没在长时间的真实轨迹上验证（第 11 步）~~。第 11 步在 `islands-roam` 的真实聚散轨迹上量过，修了一个让人多的大岛永远拆不开的问题，参数的结论见下面「第 11 步的实测」。
8. `island_threads` 的缺省值第一次启动时写进 `bamboo.toml`，把服务器目录搬到核数不同的机器上不会重算；桌面端设置页没有 `island_dead_seconds`。
9. `docs/profiling.md` 第 14 节的岛基线和 `docs/performance-optimizations.md` 第 22 节的 `islands-8` 数字是在「假玩家全部留在第 0 组」的场景下量的（见 `docs/profiling.md` 16.1），机器和掉落物照样分在各组，但玩家没有分开。
10. （第 11 步新增）很多人在相距很远的几处之间来回跑时，路上的人和他们身后还没收回的区块不断把几处连起来，大多数时候只有一个岛，并行的收益有限（`docs/profiling.md` 17.3）；多岛的收益在玩家各自长时间待在远处时最大。
11. ~~（第 11 步新增）大岛的拆分单次耗时和岛的总大小成正比…最大 162 ms~~。第 12 步改成按区块索引、只遍历要搬的键：2 万个区块拆 400 块 dense 10.20 → 1.77 ms、sparse 1.44 → 0.37 ms，对半拆 dense 56.67 → 31.87 ms（`docs/profiling.md` 18.2）。对半拆仍和「被搬走的一半」成正比，这是下界。
12. ~~（第 11 步新增）一次没查清的不变量失败…没再出现~~。第 12 步写了确定性测试，在正常路径上复现了原文，查清根因是「拆分按瞬时位置分人、视野要到下一刻才跟上」，已修并加 3 条回归测试 + 改坏确认（`docs/profiling.md` 18.5、17.7 保留历史记录）。

**第 11 步的实测（2026-11-18）**：数字和口径在 `docs/profiling.md` 第 17 节，这里只记结论和验收。

- **端到端测试在多岛下也跑**：`TestServer::start` 不再强制精确模式，配置跟着进程（`ServerConfig::default()` 读 `BAMBOO_ISLANDS` / `BAMBOO_ISLAND_THREADS`），验收两种各跑一遍。缺省配置下原有的 `mc-bamboo-server` 端到端测试连跑 5 遍全过，没有一条要改成语义比较（它们的玩家都在出生点附近，一个岛）。新增 `tests/islands.rs` 两条：一名玩家 `/tp` 到几千格外（另一个岛）以后聊天两个方向都到、远处的人 `/setblock` 出生点旁边的方块旁边的人看得见、对别的岛上的人 `/tp` 有反馈有效果、传送回来两边互相看得见；远处的人下线再上线所有人收到消息。期望只看玩家收到什么，精确模式也跑也过。顺带：测试客户端读 `player_position` 时原来断言「全部是绝对坐标」，`/tp <坐标>` 不改朝向时官方发「朝向相对」（24），改成只断言位置和速度是绝对的，并把位集记下来给测试比。
- **复查上一段放宽的地方**：`tick_until_chunk`（`edited_chunk_is_resent_with_the_edit`、`a_chunk_sent_again_has_the_edit_and_the_block_entity` 用）原来一律允许等 3 刻，改成按这一步跨不跨岛给：玩家现在的岛就是新位置的岛（一个岛、或者多岛但没跨）只给 1 刻、当刻要到，真跨岛才给 2 刻；改坏确认：一律只给 1 刻时，多岛的已加载模式两条都失败，别的配置都过（只有那里真跨岛）。`the_cache_forgets_chunks_nobody_tracks` 原来只查玩家所在的岛和家岛，改成别的每个岛都没人、缓存整个是空的。按岛查找的 `player` / `move_to_position` / `ensure_loaded` / `assert_tick_sets` 逐条看过：它们找的是「玩家 / 区块在哪个岛」，同一刻的要求没有放松，「每个玩家、每个区块恰好在一个岛」由不变量断言保证，保持不变。`a_far_teleport_lands_on_its_own_island_a_tick_later` 的「≤ 2 刻」就是「晚一刻」本身，不改。
- **单岛慢态**：同一时段交替比较齐步精确模式、一个岛分离驱动、缺省多岛三种配置 40 次，齐步、没有 tick 线程的精确模式也出现同样的慢态（10 次里 7 次），慢态时主控和岛一起慢，和多岛无关，不用修（`docs/profiling.md` 17.4）。
- **长时间压力**：`islands-roam` 一小时，全程全量对照和不变量断言，0 崩溃、0 死锁、0 不变量失败、0 判死、0 丢刻；内存涨到约 1.4–1.5 GiB（已加载约 2.2 万个区块）就平了，后半小时斜率 −8.9 MiB/h；合并 / 拆分每小时 53 / 55 次，照做前最多等 3 刻（`docs/profiling.md` 17.3）。之前的几次试跑撞出并修掉了两个问题：① 分区器只要岛里新添一个 section 就取消待拆分，人多的大岛永远拆不开，改成只由连通性检查取消；② 跨岛搬人和搬落到别的岛上的实体也要从原来的岛拆一块，却没像拆合那样等回执交回，收包阶段触发时 panic「交回还没处理完就拆岛」，改成等两边都交回再搬、等的时候先记进跨岛途中。两条都有回归测试和改坏确认。另有一次没复现的不变量失败（`docs/profiling.md` 17.7）。
- **调参**：迟滞 200 → 60 刻、拆分距离 4 → 3 和缺省交替比较，岛数、拆合次数、每刻耗时都在噪声内，限制岛数的是一直有人把几处连着，不是参数，**三个参数都不改**；合并拆分没有显式的频率上限，实测频率和等待（每小时各 50–150 次、最多等 3 刻）不需要加；`island_threads` 在低负载时复测，4 条以后收益很小、8 条和 7 条差 3%，**缺省公式不改**（17.5、17.6）。
- **压测钩子的放人**（`command::place_player`）：控制台的 `/tp` 已经能带坐标，但它是要等全部岛停放的主控命令（而且现在在要整个世界的表里），进服时成批分组送人会一再卡住，钩子继续用直接放置；`islands-roam` 另外照常从控制台发 `/tp`。
- **验收**：`fmt --check`、`clippy --workspace --all-targets` 0 警告；`cargo test -p mc-bamboo-game -p mc-bamboo-world -p mc-bamboo-server -p mc-bamboo-blocks` 缺省配置和显式精确模式各一遍；`BAMBOO_TEST_LOADED=1` 的 game 两种配置各一遍；hy4 探针缺省配置和精确模式各一次（结果见第 11 步的交回报告）。

**第 12 步的实测（2026-11-18/19）**：完整数字、分段耗时、口径和主控交付调研在
`docs/profiling.md` 第 18 节，这里只记结论和取舍。

- **测量**：`world/island_split_bench.rs` 两个 `#[ignore]` release 基准，负载 dense（每区块
  一套内容，上界）/ sparse（每 4 × 4 一套，更接近真实世界）；改前 / 改后两个二进制共用同一份
  基准和分段计时，只差算法，同一时段 A-B 交替 5 轮、每轮 9 次取中位数（20:05–20:06，
  负载 9.5–20）。分段计时 `lap` 只在 `cfg(test)` 生效，正式构建是空函数。
- **第 1 项达标**：2 万区块的岛拆出 400 块 dense 10.20 → **1.77 ms**（目标 < 10 ms）、
  sparse 1.44 → 0.37 ms；中间挖一块 13.77 → 2.75 ms；对半拆 dense 56.67 → 31.87 ms、
  sparse 31.59 → 9.29 ms。改动：`pos_map.rs` 的按区块索引（容器 / 方块组件 / 命令方块 /
  讲台书）、实体表和方块实体的 `by_chunk`、`split_parts` 按 section 枚举 4 × 4 个区块、
  `Chunk` 高度图 / 天空光源和光照柱装箱 + 便宜哈希、`TickLevels` 批量集合拆合并去掉只测试
  读的有序副本。改坏确认：7 类索引各漏一项都被 `an_entry_missing_from_a_chunk_index_is_caught`
  抓到，23 类 `IslandPart` 漏搬的离线 / 运行时对照照旧全过。
- **第 2 项没达标**：命令本身 0.04 ms（新指标 `island_world_command`），拼和拆才是全部代价；
  4 岛 × 4900 dense 39 / 90 → 21 / 49 ms（合计 ≈ 69），sparse 24 / 46 → 6.8 / 13.2 ms
  （合计 ≈ 20），3 岛大发起岛 17.6 / 45.2 → 9.7 / 22.2 ms。**拆回去不重新算连通性**：
  `unify` 记下每个岛的区块 / 玩家 / 随机源 / 时钟差，`divide` 原样按名单拆回。又给
  `TickQueue::split_off` 加了「搬走的多时整批重建两棵有序队列」，dense 对半拆再降 12%、
  4 岛拼 / 拆再降约 9% / 14%，sparse 基本不变；收益明显变小就停了。
  **没改 4.5 的范围语义**：12 条要整个世界的命令一条没动。剩下的瓶颈是「把全部岛的
  `Region` 搬两遍」这个结构本身，下界 O(已加载区块数)；要进 20 ms 得做只读视图或缩小
  命令范围，后者改语义，按任务书不做、列为建议（18.4）。
- **第 3 项：那次不变量失败查清并修了**。确定性测试（拆分决定与照做之间直接放人）在
  **正常路径上就复现了 17.7 的原文**；根因不是名单过期，而是 `split_parts` 按瞬时位置分人、
  `split_ready` 只查视野中心。直接放人（死亡重生的 `place_player_at_respawn`、压测钩子、
  `/tp`）先改位置，视野要到岛下一次 tick 才跟上，这中间照做拆分会把玩家连同旧岛的跟踪
  区块搬进新岛，那片之后的方块更新只发给新岛自己的玩家，他永久漏包——不能靠放宽断言遮。
  修法：按**视野中心**（正在跟踪的区块）分人，跟踪范围跨切口就推迟拆分并记
  `island_split_deferrals`，推迟有界（测试断言 6 刻内消失），「跟踪区块属于本岛」的断言
  保持严格。3 条回归测试（直接放人、重生放置路径、视野钉在切口上）各带改坏确认
  （`Master::split_by_position` 改回瞬时位置：前两条报出历史原文，第三条当场拆、推迟 0 次）。
  **补（线程复查第二轮的复查，R2）**：拆分推迟期间 `relocate_players` 也不能把要拆走那一组的
  玩家先搬到新编号的岛上（分区器已经说他脚下归新编号，区块却还在原岛，先搬的话他跟踪的
  区块全在别的岛上、照样漏包）。现在 `waits_for_split`：有排着的拆合、脚下区块还加载在别的
  岛上时人留在原岛（不记跨岛途中），拆分照做时按视野中心跟区块一起走；没有排着的拆合时
  只多一次布尔判断。第三条测试的玩家改放到离切口比跟踪半径远的地方（以前靠提前搬人才解开
  推迟），改坏开关 `split_by_position` 连这条一起关掉，模拟修之前的整套口径。回归测试
  `a_postponed_split_does_not_move_its_players_ahead_of_their_chunks`。
  **第二种猜测**（和 17.2 第二行「搬人没等回执」同源）不由这次修复覆盖：那次管的是
  「回执交回前不能拆岛」的时机，这次管的是「玩家分到哪一边」的归属，两条互不替代。
- **第 4 项只调研**：主控「每刻约 5 ms」拆成收包 / 刷出 / 收尾（`inbox` 7.3、`flush` 6.1、
  `tick_tail` 4.3 ms，含全量对照）、票表等级传播 0.62、Director 推进 0.94、
  交付 / 收回子段合计约 1.0、编码 / 拼帧 0.25 ms；压缩 0.97 ms 在连接任务里、不进
  `tick_total`。列了 5 种办法（把编码 / 交付挪到岛或单独线程、按岛分片票表、并行串行
  父阶段、调大交付批次、先补子段计时），结论是**不建议这一轮动结构**：编码和压缩已经在
  别的线程，挪动最多省 0.25 ms/刻却要改共享帧和 `ChunkStore` 的所有权；先给
  `inbox` / `flush` / `tick_tail` 补子段计时再说（18.6）。
- **建议（不做）**：某些要整个世界的命令其实只涉及两三个岛，可以在命令解析阶段按范围
  缩到涉及的岛；但 4.5 的表是已定的范围语义，这一步不改。
- **验收**：`fmt --check`、`clippy --workspace --all-targets` 0 警告；
  `cargo test -p mc-bamboo-game` 缺省、`BAMBOO_TEST_LOADED=1`、显式精确模式各一遍
  （各 1138 个 0 失败）；`cargo test -p mc-bamboo-server`（全过）；hy4 探针两种配置
  （端口 26510 / 26520）各 760/760、正常关服、`world-dir` 通过；齐步 / 精确模式逐位
  一致照旧（`world/island_split_tests.rs` 的拆合不改内容对照、全量对照、23 类改坏确认
  全部保留，一条没删、没放宽比较）。
- **10 分钟 `islands-roam`**（02:46–02:56，40 人、全量对照和不变量断言、负载 4.3–15.4）：
  0 崩溃 / 0 死锁 / 0 不变量失败 / 0 判死 / 0 丢刻；拆分 11 次 max **17.28 ms**
  （第 11 步一小时 162 ms）、整个世界命令 11 次拼 max 5.97 / 拆 max 13.32 ms
  （原 125 / 248 ms）、命令本身 max 0.092 ms；`island_split_deferrals` 全部 19 份报告
  都是 0，新增的推迟没让忙岛一直拆不开。数字与口径见 `docs/profiling.md` 18.2。

### 6.1 单岛阶段（第 0–7 步）怎么验

- 每步都跑：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets` 0 警告、`cargo test --workspace`、`BAMBOO_TEST_LOADED=1 cargo test -p mc-bamboo-game`、`cargo check -p mc-bamboo-vanilla --no-default-features` 0 警告、`tools/probe.sh --loaded`、hy4 探针、方块 / 实体 / 世界生成各 oracle。
- 第 1–5 步只有一种模式，上面这些就是逐位一致的验收。
- 第 6 步起有两种模式，上面这些分两遍：
  1. **显式精确（齐步）模式**：全部对拍、探针、要求逐位一致的测试，逐位一致。这些入口在第 6 步就改成显式选模式，不靠缺省值（第 9 节第 7 条）。
  2. **缺省配置**：全套测试和探针都过。第 6 步缺省仍是齐步，这一遍和上一遍相同；第 7 步验收通过后缺省是分离驱动，这一遍就是分离模式。分离模式下「交付晚一刻」引起的断言变化逐条列出来，确认只有时序、没有内容差别。
- 性能：`islands-1`、`spread-16`、`normal-20-walk` 同轮 A-B-A 交替（`compare-partition-overhead.sh` 的做法），中位数在噪声内；第 7 步另比「分离（新缺省）」对「齐步」。

### 6.2 多岛阶段（第 8–11 步）怎么验

多岛之间的先后本来就不固定，不能和精确模式逐刻比。替代办法：

0. **两遍照旧**：显式精确模式下 6.1 的全部逐位一致验收照旧要过；第 10 步验收通过后缺省是多岛，缺省配置下全套测试和探针也都要过。
1. **分开跑 = 一起跑**。同一个世界里放两组相距很远的内容（`islands-2` 的布局，去掉随机），一份强制切成两个岛、用确定性的单线程驱动（两个岛按编号轮流跑、同步推进），另一份每组单独起一个世界跑同样的刻数。每个岛的内容指纹和「单独跑」的那份逐刻相同。前提：岛的随机源只由岛自己的起源 section 派生，不依赖拆分的先后；天气不碰岛的随机源；实体网络 ID 不进指纹。
2. **拆合不改内容**。齐步驱动（所有岛每刻都跑一次）下，按随机时刻强制拆分和合并，和「从不拆」的单岛逐刻比内容指纹。为了排除随机数，场景用 `randomTickSpeed = 0`、不用随机数的机器（第 12 节九台机器里除了发射器、投掷器的都行）。改坏确认：故意漏平移一类时间、漏搬一类表，要能报出来。
3. **不变量的压力测试**。随机走动、随机传送、随机进出服的假玩家，tick 线程 1 / 4 / 8 条，每次主控处理交回时断言：不同岛的已交付区块不相邻；每个已交付区块恰好在一个岛；每名玩家在他所在区块的岛里；玩家追踪的区块都在他的岛里；实体网络 ID 全进程唯一；停放中的岛没有被调度。
4. **线程数无关**。没有跨岛交互（没人跨岛传送、没有跨岛命令）的场景里，每个岛的内容和线程数无关。
5. **性能**：`islands-K` 与 `docs/profiling.md` 第 14 节同轮对比（目标接近 14.2 的上限）；`normal-*` 和 `spread-16-players`（一个岛）不变慢；合并 / 拆分的次数、等待时间、单次耗时进剖析器。第 11 步的长时间压力在缺省配置（分离驱动 + 多岛）下跑。

---

## 7. 和别的分支的冲突

| 分支 | 在改什么 | 和本计划哪些步重叠 | 建议 |
|---|---|---|---|
| `wg-feature-view` | `director_host.rs`（`run_task` 的 Generate / Assemble、`partials`、`feature_deltas`）、`mc-bamboo-world/src/director/`（`Task::Generate.neighbors`、写范围、`pyramid.rs`）、地物阶段的任务结构 | 第 6 步（`director_host.rs` 的邮件路径、`state.rs` 的 `RegionMessage`）、第 8 步（`pump` 和 `classify`）、第 10 步（`Deliver` 的目标岛） | 第 0–5 步不碰 Director，可以马上开始并行做；第 6 步改的是 `pump` / `flush_region_mail_into` / `region_message` / 存盘那几个函数，和 `run_task` 不是同一段，但在同一个文件里，**等 `wg-feature-view` 合进 main 之后再开工**，避免两边都在大文件里改 |
| `wg-struct-gaps` | `mc-bamboo-worldgen/src/structure/` | 无 | 无 |

---

## 8. 风险、要先量的东西、对总设计稿第 6 节的修改建议

### 8.1 风险和要先量的

1. ~~**实体阶段在大 `Region` 里超线性**（`docs/profiling.md` 14.3）。不查清楚的话，岛的收益里有一部分其实来自「表变小」，单岛修好之后上限会回到 K 倍以下。列为第 0 步。~~
   **第 0 步已结案**：不是「表变小」或空间索引的缓存问题，而是 `pickup_for` 的
   全表扫描，是本该在单岛修掉的 O(K²)。修后同轮复测 K=8 的上限 6.09×（修前 8.78×），
   已经低于 K；`islands-K` 的基线数字见 `docs/profiling.md` 14.3 第 2 条。
   剩下要量的：`entity_tracking::sync` 每刻全表一次、 `update_pairings` 对每个实体扫
   全部玩家（在 `entity_sync_and_tracking` 阶段，K=8 时每组 0.16 ms），
   以及第 7 步的主控 ↔ 岛交接开销。
2. **主控和岛的交接开销**。只有一个岛时分离驱动比齐步多两次线程切换；第 7 步要量，目标每刻 < 50 µs。
3. **合并 / 拆分的单次耗时**。要搬几百到几千个区块；现有的逐柱取放每柱都重算邻居段计数，必须做整批搬（3.3）。第 9 步先做微基准，超过 5 ms 就要调大网格或分摊。
4. **主控是单点**（总设计稿 17.7）。票的等级传播一次玩家跨区块是 126–141 µs（`docs/chunk-tickets.md` 第 5 节），多岛之后所有岛的玩家移动都排在主控上。基线里 80 人游走时 `ticket_update` 只有 0.04 ms / 刻；飞行场景要另量。
5. **实体移进未加载区块的现状没核对**（4.1）。第 10 步之前读代码确认。
6. **随机数的分配**：天气、战利品序列、岛的随机源都会变。精确模式不受影响，性能模式写进第 13 节差异清单。
7. **分离驱动下交付晚一刻**会让少数已加载模式测试的时序断言变化，要逐条确认只是时序。
8. **分区器的迟滞参数**（4×4 网格、合并距离 2、拆分距离 4 + 10 秒）没有在真实玩家轨迹上验证过；第 8 步「只算不用」就是为了先量。

### 8.2 改总设计稿第 6 节的地方（已同意，2026-11-17 已同步进总设计稿）

第 1–7 条已改进 `docs/world-model-design.md` 第 6 节原文（6.1、6.2、6.3、6.4、6.6），并顺带改了 4.2 里两处引用 `time_offset` 的地方；第 8 条是对第 16 节的说明，不改第 6 节。

1. **6.1：岛按「票想要加载的区块」划分**（加载等级 ≤ 33，加上还没收回的），而不是「已交付或正在交付」。理由：合并在生成期间完成，不卡交付；玩家的视野不会因为中间几个没生成好的区块被拆开（4.2 的推导依赖这一点）。代价是岛比实际加载的稍大，按 4×4 网格本来就粗，影响可以忽略。
2. **6.3：去掉「每个区块束带 `time_offset`」，改为合并时把被吸收方的绝对时刻整体平移。** 理由：存盘格式里的时间全是相对的，绝对时刻只出现在 5.1 表里的七类内存数据中；合并本来就要搬这些表，顺手平移是一次线性扫描；每区块一个 offset 却要在每次读计划刻 / 休眠日程时多做一次加法，而且第 1 步已经证明计划刻热路径对这种常数很敏感。
3. **6.2：追赶规则写成「每个岛落后 2 秒以内连续追赶」**，和现状一致（总设计稿第 1.1 节和第 6.2 节原来互相矛盾）。已定（第 9 节第 5 条）。
4. **6.6：实体 ID 用一个共享的原子分配器，不预发号段。** 玩家已经这么做；实体 ID 不存盘；一次原子加的成本可以忽略。测试里比较内容时不比较网络 ID。
5. **6.6：补上「全局帧和跨岛聊天经岛的信箱，一名玩家只有他所在的岛写」**，以及签名聊天的接收方状态由接收者的岛维护（第 2 节第 2、3 条）。
6. **6.6：天气由主控用自己的随机源推进**（性能模式），精确模式仍用唯一的岛的随机源。加进第 13 节差异清单。
7. **6.6：命令按 4.4 分三类**，全局类和控制台命令在主控执行。原文「涉及别的 region 的由主控分发」只覆盖了第三类。
8. **第 16 节第 4 步「维度之间并行」**：Bamboo 现在只有主世界，这一条现在没有收益。本计划的第 1–7 步对应它的「精确模式成形」部分。

---

## 9. 已经定的事

2026-11-17 用户答复。每条先写原来的问题，再写决定。

1. **步骤和顺序**：照第 6 节的 0–11 做，第 0–5 步不碰 Director、可以马上开始，第 6 步等 `wg-feature-view` 合入。
   **决定：照建议。**
2. ~~**第 0 步**：先查实体阶段的超线性，再开始拆分。~~ 已做完（第 6 节第 0 步）；第 1 步随第 1 条一起开工。
3. **岛的划分依据**改成「票想要加载的区块」（8.2 第 1 条）。
   **决定：照建议。** 总设计稿 6.1 已改。
4. **`time_offset`** 改成「合并时整体平移」（8.2 第 2 条）。
   **决定：照建议。** 不在每个区块上存偏移；总设计稿 6.3、6.4 已改；第 3 步给 5.1 表里的数据加 `rebase(delta)`。
5. **追赶规则**：每个岛沿用现在的「落后 2 秒内连续追赶」，还是照总设计稿 6.2 的「最多 2 刻」？
   **决定：每个岛沿用「落后 2 秒内连续追赶」。** 总设计稿 6.2 已改。
6. **实体 ID** 用共享原子分配器、不预发号段（8.2 第 4 条）。
   **决定：照建议。** 总设计稿 6.6 已改；第 2 步实施。
7. **默认驱动**：原建议是第 6、7 步做完、多岛上线之前缺省仍是齐步，分离驱动和多岛都由 `bamboo.toml` 打开，第 11 步验收后再改缺省。
   **决定：改了，新模式默认开启**（用户原话：「这里我建议默认开启吧，因为是很大的优化点」）。落实方式：
   - 分离驱动（第 7 步的 `island_threads`）和多岛（第 10 步的 `islands`）**各自在那一步的验收通过后缺省就是开**，不再等第 11 步；
   - 精确 / 齐步模式保留为配置项，供对拍和测试用；
   - 所有要求逐位一致的测试、对拍、探针必须**显式**选精确模式，不能依赖缺省值（第 6 步加上这个显式选择）；
   - 第 6、7、10 步的验收包含「缺省配置下全套测试和探针都过」（6.1、6.2）；
   - 第 11 步改成「长时间压力验收和调参」。
8. **天气的随机源**：性能模式下由主控单独持有，天气序列和原版不同（8.2 第 6 条）。
   **决定：照建议。** 多岛时主控单独持有天气的随机源；精确模式仍用唯一的岛的随机源。总设计稿 6.6 已改；差异在第 10 步写进总设计稿第 13 节。
