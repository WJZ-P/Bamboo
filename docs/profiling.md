# 剖析器与压测工具

`mc-bamboo-game/src/profiler.rs` 给世界线程每刻记一份耗时直方图。本文说明怎么打开它、
报告里每一项是什么、怎么用假玩家给服务端加负载，以及第一份基线数据。后面几节按时间顺序
记了区块平面（第 8–10 节）、交付/收回的分配（10.6）和区块计算池（第 11 节）的对比；
第 12 节是重负载场景和按区块的三个方块侧阶段耗时（多区域 tick 第 0 步）。
`world_dir` 和 `chunk_worker_threads` 都能从压测工具的 `serve` 子命令行给，见第 3 节。

## 1. 打开剖析器

设环境变量 `BAMBOO_PROFILE=<秒>` 后启动服务端。世界创建时读一次，按这个间隔用
`tracing::info!` 打一份报告，打完把样本清零，下一份报告只覆盖之后的那些 tick。
没设、设成 0、负数或解析不了都当成关闭（仍累计但不打印）。
`BAMBOO_PROFILE_CHUNKS=1` 另外打开「按区块记计划刻 / 方块事件 / 方块实体三个阶段」的统计，
报告末尾多一段 `chunk-phases`；默认关，关着时零开销。见第 12 节。
`BAMBOO_PROFILE_SLOW_MS=<毫秒>` 打开慢刻明细（默认关）：一刻的「开始迟到 + 主控整刻」达到门槛就打一行
`slow tick <序号>: total=… late=… wait=… recall=… | 主控各阶段 | sub 子段 | island <编号> busy=… 岛各阶段`，
设成 `0` 每刻都打。`late` 是这一刻比计划晚开始多久（含睡醒前收回 Director 的等待），`wait` 是主控等岛
交回（含等岛期间借出的 Director 收回），`recall` 是这一刻记下的 Director 收回等待之和，`busy` 是岛线程
上真正跑这一刻的时间；`wait − busy` 就是派出、交回两头的交接缝。见第 36 节。

```bash
BAMBOO_PROFILE=10 cargo run --release --bin bamboo
```

`RUST_LOG` 可以调日志级别，默认是 `info`；剖析报告是 `info` 级别的，日志级别调到
`warn` 以上就看不到。报告打在服务端进程的标准输出里。

## 2. 报告里每一项

报告分两段。第一段 `phases (by mean)` 按平均耗时降序列出 `World::tick` 的阶段：
`inbox`（处理入站消息）、`delivery`（Director 信箱泵和区块交付/收回）、
`light_updates`、`weather_and_time`、`scheduled_ticks`、
`random_ticks`、`block_events`、`entities`、`entity_compute`、`entity_commit`、
`block_entities`、`player_misc`、`views`、`block_change_broadcast`、
`entity_sync_and_tracking`、`chunk_sending`、`flush`、`tick_tail`。
每行是 `count`（样本数）、`mean`、`p50`、`p95`、`p99`、`max`，单位 ms。
分位数落在对数直方图的桶下界上，是偏保守的估计；桶在 0..15 ns 是逐纳秒，
之上每个 2 的幂再分 8 份，相对误差不超过 12.5%。

实体阶段按驱动分：精确驱动（默认，`bamboo.toml` 里 `entity_threads = 0`）只记
`entities` 一段，算完立刻落地；并行驱动（`entity_threads ≥ 1`）记
`entity_compute`（只读算阶段）和 `entity_commit`（发布状态、按 uid 升序应用命令、
发效果）两段，`entities` 没有样本。所以报告里有 18 个阶段，但任何一次运行只会有
17 个阶段有样本。**实体并行驱动用启动时建好的常驻线程池 `WorkerPool`**（`entity_threads` 控制）；
常驻的 `ComputePool` 是区块计算池，只跑区块的 `Decode` / `Generate` / `Save`，
不接实体驱动（`chunk_worker_threads` 控制，见第 11 节）。两处不要混淆。

第二段 `metrics` 里，`tick_total`、`tick_start_lateness` 和
`tick_interval_deviation` 是时间（ms）：

| 名称 | 含义 |
|---|---|
| `tick_total` | `end_tick − begin_tick`，一刻的实际总耗时 |
| `tick_start_lateness` | 实际开始时刻减去调度器给出的应开始时刻；提前醒了记 0 |
| `tick_interval_deviation` | \|相邻两刻**实际起点**的间隔 − 50 ms\|，设计稿 1.2「抖动 < 2 ms」看这一项 |
| `inbound_messages` | 每刻从信箱取出并处理的入站消息数，含上一刻之后在刻间处理掉的 |
| `between_ticks` | 两刻之间处理一轮请求花的时间，从抽队列到刷出回应；一轮一个样本，不算进 `tick_total` |
| `online_players` | 每刻开始时的在线玩家数 |
| `due_scheduled_ticks` | 每刻开始时到期的方块/流体计划刻数 |
| `entities` | 每刻开始时的实体数 |
| `chunks_sent` | 每刻写进出站缓冲的区块数；这一刻一个都没发也要记 0 |
| `chunks_delivered` | 这一刻 region 收下的区块数；一个都没收也要记 0 |
| `chunks_reclaimed` | 这一刻 region 交还的区块数；一个都没交还也要记 0 |
| `chunk_latency_us` | 一个区块从进入待发送集合到写进出站缓冲，过了多少微秒（墙上时间） |
| `flush_bytes` | 这一刻 `Links::flush` 交给连接层的全部 `Outgoing` 的未压缩字节数；一个都没有也记 0 |
| `skipped_catch_ups` | 这段时间内放弃追赶的次数（只有累计值，没有直方图） |
| `loaded_chunks` | 这一刻开始时已加载的区块数；无限模式记 0 |
| `parked_chunks` | 这一刻交付/收回之后停放表里的区块数 |
| `compute_in_flight` | 这一刻交付/收回之后已经交给计算池、还没回来的区块任务数（上限是线程数 × 4，存盘不受上限）；内联执行器（`chunk_worker_threads = 0`）恒为 0 |
| `compute_backlog` | 同一时刻宿主手里还没交给计算池的区块任务数（按离玩家的距离补进池子）；内联执行器恒为 0 |
| `master_busy` | 只在分离驱动（`island_threads ≥ 1`）下记：主控线程这一刻自己干活的时间，即 `tick_total` 减去等岛交回的那段（岛的实施计划第 7 步） |
| `island_busy` | 只在分离驱动下记：岛这一刻在 tick 线程上跑的时间 |
| `island_handoff` | 只在分离驱动下记：交接本身，派出到 tick 线程开跑，加上岛跑完（主控自己的活也做完）到主控接着干活 |
| `island_unify` / `island_divide` | 多岛：一条命令把几个岛临时拼成一个 / 再按原样拆回去的耗时（真的拼了才有一条样本；2026-12-23 以前没拼的也记一条 0） |
| `island_world_command` | 多岛：要看全部岛的命令本身执行的耗时，不含拼和拆（每条命令一条样本，第 12 步） |
| `island_borrowed_islands` | 多岛：这条命令动过几个岛，含发起人的岛，1 表示只在自己的岛上动手（只看不动的不算），退回全拼 = 全部岛（每条命令一条样本，计划 4.5.1） |
| `island_world_command_fallbacks` | 多岛：说不清要碰哪些岛、把全部岛拼起来的次数（每次一条样本，计划 4.5.1；看压测里的比例） |
| `island_borrowed_gamemode` / `_hurt` / `_effect` / `_execute` | 多岛：同 `island_borrowed_islands`，只记 `/gamemode`、`/kill` 和 `/damage`、`/effect`、`/execute` 这一类（按顶层字面量分，每条一条样本，计划 4.5.1） |
| `island_fallback_gamemode` / `_hurt` / `_effect` / `_execute` | 多岛：上面四类各自把全部岛拼起来的次数（每次一条样本） |
| `island_split_deferrals` | 多岛：因为某名玩家跟踪的区块跨了拆分切口而推迟的次数（每推迟一次一条样本，第 12 步；见 18.5） |

分离驱动下 `delivery` 阶段记的是和岛并行的那段里主控推进 Director 的耗时；岛在 tick 线程上
开跑和交回主控时各重新计一次 `lap`，交接本身只进 `island_handoff`，不混进相邻的阶段。

`tick_start_lateness` 量的是「每刻都比计划晚多少」，`tick_interval_deviation` 量的是
「刻与刻之间均不均匀」：睡眠精度带来的固定 4 ms 偏差只会出现在前一项里。
刻间隔偏差的口径是**只统计相邻两刻都按 50 ms 网格正常调度**的那一对
（上一刻睡过、这一刻没在追赶、也没放弃过追赶）：落后时连续跑的刻之间没有睡眠，
间隔由上一刻的耗时决定，量的是完全不同的东西，会把偏差撑成几十毫秒，
所以追赶中的刻既不记样本、也不作为下一对的基准；放弃追赶后重新起步的
第一对同理不记。每份报告打印清零样本时也会丢掉「上一刻」的基准，
所以跨报告的第一对不算样本。

`chunk_latency_us` 是墙上时间：区块进入 `pending` 时记 `Instant`，写进出站
缓冲时取经过的微秒数，不再是「过了几 tick」。稳态下同一刻入队、同一刻
发出的区块读数很小但不是恒为 0；它只覆盖排队到写出这一段，不含读盘，
不能直接和设计稿的「读盘 p95 < 100 ms」比较。`flush_bytes` 是压缩前的字节数
（共享区块帧按引用展开计数），用来看每刻出站量，不含连接层自己的心跳等包。

第三段 `sub-phases (per tick total, ms)` 把一个阶段拆成互不重叠的子段，
格式和 `phases` 一样，但每刻每个子段**只记一条「这一刻合计」样本**
（同一刻调用多次就累加），所以子段的 `count` 和 tick 数相同：

| 名称 | 含义 |
|---|---|
| `ticket_update` | `TicketOp` 应用到票表 + `TicketTable::run_updates()` + Director 消费等级变化列表 |
| `director_events` | Director 处理事件、派任务和写信箱（不包含 region 的插入/取出） |
| `director_ack` | 交付/收回的回执（含盒子判「原不原样」，`pristine_check` 单独再记一份） |
| `pristine_check` | 收回的盒子判「原不原样」的独占耗时 |
| `delivery_light_finish` | 交付/收回之前强行把光照算完 |
| `deliver_storage` | 交付：把世界层（方块、光照、3×3 段状态）放进 `ChunkStore`，并装入这一列的 POI 段（含村庄距离的更新） |
| `deliver_tables` | 交付：容器、计划刻、方块实体、实体等各张表放进 region |
| `reclaim_storage` | 收回：从 `ChunkStore` 取出区块柱（含 `unload` 的段状态重算） |
| `reclaim_ticks` | 收回：从计划刻队列取出属于这批区块的刻 |
| `reclaim_block_entities` | 收回：从方块实体表取出 |
| `reclaim_tables` | 收回：容器等按方块位置索引的表、红石记忆、POI 段（含村庄距离的更新）、变化和区块包缓存 |
| `reclaim_entities` | 收回：从实体表取出 |
| `levels_update` | 一批交付/收回/等级变化之后增量重算 `TickLevels` 的档位集合 |
| `mail_sort` | 信箱里剩下的交付/收回按到玩家的距离排序 |
| `return_boxes` | 把收回的盒子（或还在信箱里排队的盒子）交还 Director |
| `encode_body` | 发区块：编包体（`encode_chunk_body` 及其输入） |
| `make_frame` | 发区块：拼包头、做完整帧、放进共享帧 |
| `compress_frame` | 发区块：压缩共享帧 |

子段和父阶段的 `lap` 用各自独立的时钟起点，互不重叠也不互相截断：父阶段
仍是从上一次 `lap` 到这一次的全部墙上时间，子段只是它内部几段的合计，
所以父阶段通常比子段之和大。`compress_frame` 发生在连接任务里，
用两个原子计数器把耗时取进世界线程的 tick 边界（可能和连接被唤醒的时刻
差一刻），**不计入 `tick_total`**。

数量指标的直方图记的是「每刻多少个」（区块延迟是「每个区块多少微秒」），
所以这些行的 `mean`、`p50`、`p95`、`p99`、`max` 单位不是 ms，而是每行末尾的 `unit`。
`count` / `samples` 是这段报告的样本数：`phases`、`tick_total`、
`tick_start_lateness`、`tick_interval_deviation` 和 `flush_bytes` 每刻一次
（追赶和放弃追赶的刻少掉一条间隔偏差样本），`chunk_latency_us` 每发出一个区块一次。
报告头部 `N ticks` 是这段时间内跑了多少刻。
装了插件时报告里还有一段 `plugin callbacks`：一行一个插件，格式和 `phases` 一样。
样本是岛每 32 刻结一次的窗，值是窗里抽中计时的回调自身耗时之和，也就是这 32 刻里该插件
每刻回调耗时的估算平均（每种回调 32 次抽 1 次计时，放大 32 倍再除以 32 刻），单位 ms/刻。
口径和慢回调日志相同，见 `plugin-api.md`「回调耗时和慢回调日志」。各岛的窗分别记，
混合驱动下随岛的样本并进主控报告。
`BAMBOO_PROFILE_CHUNKS=1` 时报告末尾还有第四段 `chunk-phases`：一行一个区块，
五列是 `chunk <x> <z> <计划刻ns> <方块事件ns> <方块实体ns>`，数值是这段报告的
累计纳秒（不是 ms），默认关时不打这一段；口径和读法见第 12 节。

## 3. 假玩家压测工具

`tools/mc-bamboo-loadtest`（二进制 `bamboo-loadtest`）是自己写的最小协议客户端，
不用真实的 Minecraft 客户端或服务端。它只依赖 `mc-bamboo-protocol`、tokio 和仓库里
已有的 crate。所有假玩家共用一个 tokio 运行时，每名玩家一条异步任务，
不会一名玩家一个线程。

```bash
cargo build --release -p mc-bamboo-loadtest

./target/release/bamboo-loadtest \
    --addr 127.0.0.1:25565 --bots 50 --pattern walk --layout spread \
    --duration 60 --ramp 5
```

参数：

- `--addr`：服务端地址，默认 `127.0.0.1:25565`。
- `--bots`：假玩家数，默认 1。`--ramp` 秒内均匀放人。
- `--pattern`：`stand`（原地）、`walk`（固定方向匀速，默认 4.3 格/秒）、
  `fly`（固定方向 33 格/秒，创造模式飞行）、`wander`（出生点附近半径 8 格内随机游走，
  默认 4.3 格/秒）、`live`（平常地玩：在站的地方半径 4 格里走 8 秒停 4 秒，每 2 秒挖一格再
  填回去，每 16 秒开一次箱子；快捷栏和箱子要事先摆好，见下面的 `typical-day.py`）。
  `--speed` 可以覆盖速度，超过 200 格/秒会被拒绝。
- `--layout`：`cluster`（都在出生点附近）、`spread`（每人一个不同方向，越走越远）。
- `--duration`：跑多少秒；`--ramp`：多少秒内把假玩家陆续连上。
- `--json <文件>`：额外写一份机器可读的报告，基线脚本用。
- `--view-distance` 只属于 `serve`；假玩家请求的视距固定为 8，和 Bamboo 默认值一致。
- `--name-prefix`：玩家名前缀，默认 `Bot`，加四位编号后不超过 16 个字符。

假玩家走完握手 → 登录 → 配置 → Play，离线模式，支持服务端默认的压缩（阈值 256），
不支持加密。配置阶段回应 `select_known_packs`（声明认识官方内容包）；进服之后发
`player_loaded`，回应心跳、传送确认和 `chunk_batch_finished`（期望速率 64 区块/tick，
服务端允许的上限），按 20 Hz 发 `move_player_pos` 和 `client_tick_end`。
`fly` 还发一次 `player_abilities` 的飞行位，服务端默认游戏模式是创造模式，允许飞行。
收到的其它包只统计，不解析。位置每 50 ms 前进不到 2 格（33 格/秒），
在服务端的速度检查范围内。

结束时打印：连上的、登录失败的、中途掉线的（带原因）、每秒收到的字节/包数/区块数、
每秒发出的字节数、心跳往返时间的 p50/p95/p99/max。往返时间由每秒一次的
`ping_request` / `pong_response` 量出，和心跳回应走同一条连接任务路径。

`--json` 报告里还有每名掉线玩家的编号、掉线时刻和原因，以及每秒的逐秒计数。

### 内置服务端 `serve`

命令行版 `bamboo` 和桌面端现在都从服务器目录的 `server.properties` /
`bamboo.toml` 读配置（见 `configuration.md`），人数上限、视距、压缩阈值都能改。
基线仍用压测工具自己的子命令起服：它直接用 `ServerConfig::default()`、
不读配置文件，这样 50 人和 200 人场景不必先准备一份配置文件，两个进程也分开，
不共用 tokio 运行时：

```bash
BAMBOO_PROFILE=10 ./target/release/bamboo-loadtest serve \
    --addr 127.0.0.1:25977 --max-players 500 --view-distance 8
```

`serve` 用现有的公开接口（`Server::new`、`Server::run`）起服，日志初始化方式相同；
配置是 `ServerConfig::default()`，命令行只覆盖 `max_players`（默认 500）、`view_distance`
（默认沿用 `ServerConfig::default()` 的 8）、`world_dir`（`--world-dir <目录>`，不给就纯内存）
和 `chunk_worker_threads`（`--chunk-worker-threads <N>`，缺省 0 = 内联）。
`run-baseline.sh` 里对应的环境变量是 `WORLD_DIR` 和 `CHUNK_THREADS`；`WORLD_DIR` 给了目录时
每个场景写在 `WORLD_DIR/<场景名>/`，第 11 节的计算池对比就靠这两个开关跑。
和命令行版 `bamboo` 的差别是：它不读配置文件、上面四项由命令行给、日志里第一行写的是
"loadtest server is listening"、玩家名前缀是 `Bot`。游戏逻辑、tick 顺序和网络参数
都没改。

（2026-11-28 按 D0 更新）`serve` 另有两个实验开关：`--scenario <名字>` 在服务端进程里搭
重负载场景（`spread-*` / `big-*` / `normal-*` 及新增的 `genload-none` / `genload-mid` /
`genload-heavy`：真实地形 + 红石机器 + 生物 + 飞行假玩家持续生成，见第 12 节、
`docs/performance-optimizations.md` §37）；`--director-mode tick|thread` 选 Director 的
推进方式，`tick`（缺省）是现状，`thread` 起 Director 线程并把完工组装派进计算池（集成前的
`subtick` 取值已随改法 A 的原型删除）。`thread` 档的剖析报告多一行 `director_recall_wait_us`
（世界线程每次收回宿主等了多久，微秒），`tick` 档这一行样本数恒为 0。`--scenario` 不进
`server.properties` / `bamboo.toml`；`director_mode` 在 `bamboo.toml` 里也能设。一键脚本是
`tools/mc-bamboo-loadtest/run-genload.sh`，汇总用 Node（`summarize-genload.js`，本机没有
Python）。`serve` 还会每 2 秒把本进程的 `PeakWorkingSetSize` 写成 `bench rss` 日志，供基准记
峰值内存。

（2026-11-14 按实现更新：`tools/mc-bamboo-loadtest/src/main.rs` 的 `serve`、
`tools/mc-bamboo-loadtest/run-baseline.sh` 的 `WORLD_DIR` / `CHUNK_THREADS`、本文第 11 节；合并提交 `7bc6422`、`021a26f`、`082a7c9`）

`ops.json` 的 `bypassesPlayerLimit` 现在参与登录准入：满员时只有这个位为真的 OP
能进来（官方 `DedicatedPlayerList.canBypassPlayerLimit`）。基线里的假玩家都不是 OP，
所以这一项不影响上面任何一组数据。

### 平常生存服：`typical-day.py`

`tools/mc-bamboo-loadtest/typical-day.py` 搭一个平常的生存服：真实生成的地形，60 名玩家两人一处，分在
30 处基地，另有 3 名侦察兵飞着跑图。基地六种轮着来：交易大厅、刷铁机和牧场、耕地和蜜蜂、暗室刷怪塔、
漏斗和熔炉、自由走动的小村庄。服务端是正式的可执行文件，配置全是缺省值，只改端口、离线登录、种子、
白名单和允许飞行。

```bash
cargo build --release -p mc-bamboo -p mc-bamboo-loadtest
T="tools/mc-bamboo-loadtest/typical-day.py"; A="--dir /tmp/day --bamboo target/release/bamboo --loadtest target/release/bamboo-loadtest"
python3 $T build $A                                  # 建一次地图，存成 /tmp/day/template
python3 $T run $A --out /tmp/day/a --time day        # 每次从模板的副本起服；--time night 看刷怪
python3 $T run $A --out /tmp/day/b --sample          # 另用 macOS 的 sample 采一份调用栈
python3 $T run $A --out /tmp/day/c --autosave        # 让自动保存那一刻落在窗口里（第 15 秒）
```

`result.json` 里有最慢的岛的 TPS、主控和各岛的每刻耗时（均值、p99）、`cpu_cores`、`minstr_per_tick`，以及
`threads`：各类线程（岛、实体池、区块工作线程、IO、压缩）各占几个核。线程占比看这一项，`sample` 会夸大
压缩线程。`--sample` 的结果在 `sample.txt`。

同一张地图还有一个进程内的固定负载：12 名玩家、一个岛，没有网络和多岛的时序，同一份模板每次跑的指令数差
不到 1%。`BENCH_DIGEST=1` 把收到的全部字节、实体、容器和随机源折成一个指纹，用来确认改动没有改行为。
量完停服，把每个区块盘上的和停服前内存里的逐字段比，并打印停服时整柱写、只写实体、没写的各多少个。

```bash
BENCH_TYPICAL_DAY=/tmp/day/template cargo test -p mc-bamboo-game --release --lib typical_day \
  -- --ignored --nocapture --test-threads 1
```

### 量进服和传送：`join-bench`

上面的假玩家每批都要「每刻 64 个区块」，量不出真客户端进服要多久。`join-bench` 照抄客户端的限速
（`ChunkBatchSizeCalculator`），并在自己这一侧模拟链路：

```bash
./target/release/bamboo-loadtest join-bench --addr 127.0.0.1:25977 \
    --bots 1 --rtt 100 --mbps 10 --client-view-distance 10 --teleport 5000,5000
```

- `--rtt` 毫秒、`--mbps` 兆比特每秒：往返时延和下行带宽，含 TCP 慢启动。缺省都是 0，直连。
- `--bots`、`--ramp`：人数，和多少秒内陆续连上（缺省 0，一起涌入）。
- `--teleport x,z`：铺满视距后用 `/tp` 传送过去再量一遍，假玩家要先是管理员；`--teleport-spacing` 让每人落点隔开。
- `--settle`：铺满以后再停几秒，量闲下来的往返。
- `--together '<步骤>;<步骤>'`：全员都铺满以后在同一时刻做同一件事，每隔 `--every` 秒（缺省 4）一件。`leave` 是全员
  同时断开（后面还有步骤就隔一段再一起进来），`each:<命令>` 是每人各发一条（`{i}` 换成他的序号），其余是第一名玩家发的命令，例如
  `tp @a 3000 150 0`、`kill @a`（死了会自动重生）。每件事的时刻记在 JSON 的 `together` 里（Unix 毫秒），和服务端开着
  `BAMBOO_PROFILE_SLOW_MS` 打的长刻时间戳一对，就是那一刻花在哪。
- 要量加密，用 `serve --session-server http://127.0.0.1:<端口>/session/minecraft/hasJoined` 起服，假玩家会照正版
  登录加密。那个地址要自己起一个对谁都回档案的小服务。不要拿 `bamboo` 开着 `online-mode` 来量：它会把假玩家的
  名字拿去问 Mojang。

打印一份 JSON，时间都是毫秒。`join` 从开始连接算起：`login_finished`、`configured`、`play` 是各阶段走完；
`terrain` 里 `position` 是收到自己的位置，`near3` 是脚下 3×3 到齐（能站住、能走），`near5` 是 5×5 到齐
（看得见脚下的地面），`half`、`full` 是视距内到了一半和全部。`teleport` 从发出命令算起，同样几段。
`loading_rtt` 和 `idle_rtt` 是铺地形时和闲下来以后的往返。`players` 是逐人的数，`summary` 是分位数。

## 4. 一键跑基线

```bash
tools/mc-bamboo-loadtest/run-baseline.sh [结果目录] [场景名...]
```

不带参数时依次跑五个场景，每个场景结束后重启服务端，收集服务端的剖析报告
（`server.log`）和压测工具的统计（`client.log`、`client.json`）到临时目录，
结束时杀掉服务端、删掉临时目录。传了结果目录就保留目录；`KEEP=1` 也保留。
`PORT`（默认 25977）、`RAMP`（默认 5 秒）、`PROFILE_SECS`（默认 10 秒）可以改。
只想跑其中几个场景就把名字列在结果目录后面。

| 场景 | 假玩家 | 移动 | 布局 | 时长 |
|---|---|---|---|---|
| idle | 1 | stand | cluster | 30 s |
| crowd-50 | 50 | wander | cluster | 60 s |
| crowd-200 | 200 | wander | cluster | 60 s |
| walk-50 | 50 | walk | spread | 60 s |
| fly-20 | 20 | fly | spread | 60 s |

`WORLD_DIR` 和 `CHUNK_THREADS` 也在这里生效：带 `WORLD_DIR` 时每个场景用
`WORLD_DIR/<场景名>/` 下的独立真实世界目录，不带时全部纯内存；`CHUNK_THREADS`
原样传给 `serve --chunk-worker-threads`。第 11 节的计算池对比就是这两个开关加
`BAMBOO_FAKE_GEN_DELAY_US` 跑出来的。

（2026-11-14 按实现更新：`tools/mc-bamboo-loadtest/run-baseline.sh`、本文第 3 / 11 节；合并提交 `7bc6422`、`021a26f`）

脚本最后用 `summarize.py` 打一张汇总表并写 `summary.tsv` / `summary.json`。
剖析器每 10 秒打完报告就清零样本，没法从多份直方图精确合并分位数，
所以表里的时间分位数、阶段平均耗时和数量指标是**多份 10 秒报告按样本数加权的平均**；
`tick max` 是这些报告各自最大值的最大者；只统计在线人数峰值达到目标人数 90%
以上的报告。客户端的「每秒收到字节数」是整个 `--duration` 的逐秒平均。

## 5. 第一份基线数据

> 这一节和下一节是**历史记录**，里面的指标名（`jitter` / `chunk_latency_ticks`）
> 是当时的旧名，对应现在的 `tick_start_lateness` / `chunk_latency_us`（口径已改，
> 数值不能直接比较）。第 5a 节是改名之后重新跑的基线。

测量环境：

- Apple M4 Pro，10 个性能核 + 4 个能效核（共 14 核），48 GiB 内存，macOS，arm64。
- Rust 1.99.1，`cargo build --release -p mc-bamboo-loadtest`（release，默认优化档）。
- 提交 `8eec7d8`（2026-11-09，PST）。基线跑的是这一版的 release 二进制；
  之后的提交只动文档和压测工具的 tick 节奏整理，服务端的剖析器和游戏逻辑没变。
- 服务端 `BAMBOO_PROFILE=10`，`--max-players 500 --view-distance 8`，
  压缩阈值 256，离线模式，超平坦世界；压测工具 `--ramp 5`。
- 五个场景都在同一台机器上跑，服务端进程和假玩家进程会互相抢 CPU；
  这组数据不是「客户端在另一台机器」的结果。

| 场景 | tick p50 / p95 / p99 / max (ms) | jitter p50 / p99 (ms) | 耗时最多的三阶段（平均 ms） | 每刻区块数 | 区块延迟 p95 (tick) | 客户端 B/s | 掉线 |
|---|---|---|---|---|---|---|---|
| idle | 0.257 / 0.502 / 0.721 / 4.190 | 4.020 / 4.719 | random_ticks 0.217, inbox 0.034, chunk_sending 0.016 | 0.5 | 6.000 | 1 259 | 0 |
| crowd-50 | 1.485 / 3.452 / 5.287 / 19.528 | 4.107 / 4.981 | inbox 0.623, random_ticks 0.618, chunk_sending 0.271 | 20.0 | 4.365 | 333 732 | 0 |
| crowd-200 | 4.239 / 6.643 / 7.211 / 10.631 | 3.452 / 4.719 | inbox 1.343, entity_sync_and_tracking 1.302, random_ticks 1.149 | 79.1 | 4.364 | 4 975 601 | 0 |
| walk-50 | 1.966 / 3.713 / 4.412 / 6.874 | 3.626 / 4.894 | random_ticks 1.122, inbox 0.537, chunk_sending 0.315 | 29.2 | 3.201 | 212 835 | 0 |
| fly-20 | 2.556 / 4.631 / 5.549 / 11.784 | 3.495 / 4.719 | random_ticks 2.133, chunk_sending 0.433, inbox 0.234 | 52.1 | 1.295 | 133 776 | 0 |

五个场景的 `connected` 都等于目标人数，`login_failures` 和 `drops` 都是 0，
服务端日志里没有 `moved too quickly`、`moved wrongly`、飞行踢或断开警告。
心跳往返的 p99 在 0..1 ms，最大值 1..7 ms。客户端每秒收到的包/区块数：
idle 12.9 / 11.0，crowd-50 23 938.5 / 400.8，crowd-200 381 497.3 / 1 586.2，
walk-50 12 426.0 / 585.6，fly-20 2 378.9 / 1 047.2。

汇总用的报告数：idle 3 份（602 tick），其余各 6 份（约 1 204 tick）。

## 5a. 第二份基线数据（新指标）

测量环境和第一份相同（Apple M4 Pro、release 构建、五个场景、`BAMBOO_PROFILE=10`、
`--max-players 500 --view-distance 8`、压缩阈值 256、离线模式、`--ramp 5`），
日期 2026-11-10（PST），基线跑的是提交 `c7eee7a` 的工作树（父提交 `b841143`），
即第一份基线 `8eec7d8` 之后的改动只涉及剖析器指标和报告口径，游戏逻辑没变。
汇总表的列换成新指标：
`lateness` 是 `tick_start_lateness`，`interval dev` 是 `tick_interval_deviation`，
`chunk p95` 现在是微秒，`flush bytes/tick` 是压缩前的每刻出站字节数。

| 场景 | tick p50 / p95 / p99 / max (ms) | lateness p50 / p99 (ms) | interval dev p50 / p99 (ms) | 耗时最多的三阶段（平均 ms） | 每刻区块数 | chunk p95 (us) | flush bytes/tick | 客户端 B/s | 掉线 |
|---|---|---|---|---|---|---|---|---|---|
| idle | 0.311 / 0.612 / 1.027 / 28.118 | 3.670 / 5.942 | 1.354 / 6.281 | random_ticks 0.285, inbox 0.034, chunk_sending 0.018 | 0.5 | 229 376 | 3 963.2 | 1 259.3 | 0 |
| crowd-50 | 1.604 / 3.670 / 4.498 / 19.777 | 3.583 / 5.503 | 1.398 / 5.066 | inbox 0.660, random_ticks 0.656, chunk_sending 0.272 | 20.0 | 179 035 | 158 135.4 | 333 724.9 | 0 |
| crowd-200 | 3.277 / 7.602 / 8.738 / 12.961 | 5.680 / 9.437 | 2.840 / 9.088 | inbox 1.309, entity_sync_and_tracking 1.227, random_ticks 1.066 | 79.2 | 178 451 | 794 918.7 | 4 975 744.7 | 0 |
| walk-50 | 1.747 / 3.931 / 5.328 / 9.679 | 4.632 / 9.437 | 2.753 / 11.265 | random_ticks 1.039, inbox 0.586, chunk_sending 0.283 | 29.2 | 131 256 | 218 656.5 | 212 803.8 | 0 |
| fly-20 | 1.790 / 4.432 / 5.414 / 10.648 | 4.195 / 6.469 | 1.310 / 6.383 | random_ticks 1.687, chunk_sending 0.353, inbox 0.237 | 52.2 | 53 240 | 379 534.6 | 133 827.0 | 0 |

五个场景的 `connected` 都等于目标人数，`login_failures` 和 `drops` 都是 0。
汇总用的报告数：idle 3 份（603 tick），其余各 6 份（约 1 205 tick）。

新指标的读数：`tick_start_lateness` 仍稳定在 3.6..5.7 ms（p50），和第一份基线
4 ms 左右的固定晚起一致；`tick_interval_deviation` 的 p50 只有 1.3..2.8 ms，
说明刻与刻之间确实比「每一刻都晚约 4 ms」均匀得多，但 p99 在 5.1..11.3 ms，
设计稿 1.2「抖动 < 2 ms」在尾部分位数上还没达到。`chunk_latency_us` 稳态不再是
恒为 0：p95 在 53..229 ms（首批区块排队和被背压压住的那几个批次占主导，
对数直方图的分位数落在桶下界），`flush_bytes` 随人数和移动量从 4 KB/tick 涨到
795 KB/tick，和客户端每秒收到的字节数同向。

## 5b. 第三份基线数据（暂停后台编译后）

前两份基线测量时，这台机器上同时有四五个编译任务在跑（别的开发任务），尾部分位数不可信。
这一份在测量前把那些任务全部暂停、等了 20 秒：开始时 1 分钟平均负载还有 9.1（在回落），
结束时 3.7；测量期间仍有图形界面等日常进程在用 CPU（窗口服务约半个核）。所以它比前两份干净，
但不是一台空机器。其余条件和第二份相同，提交 `000d1e7`，2026-11-10（PST）。

| 场景 | tick p50 / p95 / p99 / max (ms) | lateness p50 / p99 (ms) | interval dev p50 / p99 (ms) | 耗时最多的三阶段（平均 ms） | 每刻区块数 | chunk p95 (us) | flush bytes/tick | 掉线 |
|---|---|---|---|---|---|---|---|---|
| idle | 0.382 / 0.611 / 1.071 / 4.424 | 3.408 / 4.719 | 1.486 / 4.544 | random_ticks 0.302, inbox 0.049, chunk_sending 0.021 | 0.5 | 229 376 | 3 969.8 | 0 |
| crowd-50 | 2.403 / 3.757 / 4.893 / 15.991 | 3.495 / 4.807 | 1.289 / 4.456 | random_ticks 0.876, inbox 0.866, chunk_sending 0.377 | 19.8 | 180 606 | 156 993.7 | 0 |
| crowd-200 | 6.466 / 8.738 / 9.612 / 11.749 | 4.719 / 5.592 | 1.268 / 7.335 | inbox 2.098, entity_sync_and_tracking 1.796, random_ticks 1.623 | 79.4 | 178 943 | 796 870.2 | 0 |
| walk-50 | 3.189 / 4.587 / 5.591 / 10.726 | 3.102 / 4.981 | 1.529 / 4.457 | random_ticks 1.625, inbox 0.856, chunk_sending 0.422 | 29.2 | 131 276 | 218 478.2 | 0 |
| fly-20 | 4.281 / 5.898 / 6.815 / 14.400 | 3.102 / 4.807 | 1.464 / 4.632 | random_ticks 3.294, chunk_sending 0.588, inbox 0.462 | 52.2 | 53 369 | 379 534.3 | 0 |

和第二份（有后台编译）对比，量到的是：

- `tick_interval_deviation` 的 p99 从 5.1..11.3 ms 降到 4.5..7.3 ms，p50 基本没变（1.3..1.5 ms）。
  也就是说后台编译只解释了尾部的一部分；机器安静时 p99 仍在 4.5 ms 以上，
  设计稿 1.2 的“抖动 < 2 ms”在 p50 上达到、在 p99 上没达到。
- `tick_start_lateness` 没有变化：p50 仍是 3.1..4.7 ms。每一刻比网格晚三到五毫秒，和负载无关。
- **tick 耗时反而变长了**：`crowd-200` 的 p50 从 3.3 ms 到 6.5 ms，`fly-20` 从 1.8 ms 到 4.3 ms，
  各阶段大致同比例变长。原因没有查证。一个待验证的解释是：机器空闲时，这条每 50 ms 醒一次、
  只干几毫秒的线程被系统放到了能效核或者较低的频率上；机器繁忙时所有核都在高频。
- 单刻最大值（10..16 ms）在安静的机器上仍然出现，不全是后台编译造成的。

## 5c. 四种节拍配置的对比（暂停后台编译后，历史记录）

> 这一节记的是已删除的四种节拍配置；2026-11-12 起代码里只剩 `thread::sleep`，
> 这些开关都不存在了。

提交 `3cfb30c`，2026-11-10（PST）。和 5b 一样先暂停机器上其它编译任务再测；四种配置连续跑，
每种跑 `idle`、`crowd-200`、`fly-20` 三个场景，开始时 1 分钟平均负载 7.2，结束时 3.3。
开关见第 7 节，`BAMBOO_TICK_SPIN_MAX_US` 都是缺省的 6000。

| 配置 | 场景 | tick p50 / p99 (ms) | lateness p50 / p99 (ms) | interval dev p50 / p99 (ms) | spin us/tick |
|---|---|---|---|---|---|
| plain | idle | 0.077 / 0.164 | 9.437 / 9.437 | 0.203 / 8.739 | 0 |
| plain | crowd-200 | 2.315 / 2.840 | 3.408 / 9.437 | 2.948 / 9.088 | 0 |
| plain | fly-20 | 1.065 / 1.332 | 7.166 / 9.437 | 3.320 / 9.437 | 0 |
| hybrid | idle | 0.079 / 0.174 | 3.932 / 3.932 | 0.011 / 3.932 | 474.6 |
| hybrid | crowd-200 | 2.315 / 2.753 | 0.082 / 3.932 | 0.400 / 3.932 | 2 448.9 |
| hybrid | fly-20 | 1.043 / 1.310 | 1.375 / 3.932 | 1.497 / 3.932 | 1 811.9 |
| hybrid + interactive | idle | 0.077 / 0.175 | 3.932 / 3.932 | 0.008 / 3.932 | 509.9 |
| hybrid + interactive | crowd-200 | 2.315 / 2.840 | 0.001 / 3.932 | 0.211 / 3.932 | 2 384.4 |
| hybrid + interactive | fly-20 | 1.043 / 1.497 | 3.080 / 3.932 | 1.241 / 3.932 | 1 043.8 |
| plain + interactive | idle | 0.077 / 0.207 | 9.437 / 9.437 | 0.031 / 9.437 | 0 |
| plain + interactive | crowd-200 | 2.315 / 2.665 | 3.889 / 9.437 | 2.797 / 9.088 | 0 |
| plain + interactive | fly-20 | 1.059 / 1.441 | 7.604 / 9.437 | 3.101 / 9.437 | 0 |

量到的：

- `hybrid` 把刻间隔偏差的 p50 从 0.2 / 2.9 / 3.3 ms 降到 0.01 / 0.4 / 1.5 ms，p99 从约 9 ms 降到 3.9 ms。
  代价是每刻自旋 0.5..2.4 ms，也就是一个核的 1%..5%。据此把默认值改成了 `hybrid`。
- p99 停在 3.9 ms 没有到 2 ms 以内：这一轮里 `thread::sleep` 有时会睡过头 9 ms 以上，超过了 6 ms 的
  自旋上限，那几刻来不及自旋。`idle` 场景下 `hybrid` 的 lateness p50 也是 3.9 ms，同一个原因。
  把上限调大能不能解决、要多付多少自旋，没有测。
- 把世界线程设成用户交互级 QoS，对睡过头的幅度没有可测的影响（`plain` 和 `plain + interactive`
  的 lateness、interval dev 基本相同）；`hybrid` 上的差别在场景之间方向不一致，不足以下结论。默认保持 `default`。
- 表里的分位数是对数直方图的桶下界，9.437、3.932 这类反复出现的数是桶的边界。

没有解释的：

- 这一轮的 tick 耗时比 5b 短得多（`crowd-200` 的 p50 是 2.3 ms，5b 是 6.5 ms，5a 是 3.3 ms），
  各阶段同比例变短，四种配置之间没有差别。两轮之间合入了实体系统和节拍模块，但各阶段同比例变化
  更像是处理器的状态不同（核的类型或频率），而不是代码变快了。5b 里“机器空闲时 tick 变慢”的现象
  这一轮没有重现，所以“高优先级能不能避免被放到能效核”这个问题这次没有测到。
- 同一种 `plain` 睡法，这一轮睡过头约 9 ms，5b 是 3..5 ms。
- Linux 和 Windows 上两种睡法的表现都没有测。

## 6. 从数据里看到的（第一份基线，历史记录）

- **哪一阶段最贵**：1 人空服时 `random_ticks` 占主导（0.217 ms，tick 总耗时 p50
  0.257 ms）。200 人聚集时 `inbox`（1.343 ms）和 `entity_sync_and_tracking`
  （1.302 ms）变成了前两名，`random_ticks` 只到 1.149 ms。20 人以 33 格/秒飞时
  `random_ticks` 又回到第一（2.133 ms），因为跟踪范围随位置不断变化、每 tick 要
  跑随机刻的区块集合变大；`chunk_sending` 也升到 0.433 ms，每刻发出 52.1 个区块。
- **随人数怎么涨**：同是 cluster + wander，50 人 tick p50 1.485 ms，200 人 4.239 ms，
  约 2.9 倍（人数 4 倍）；p99 从 5.287 到 7.211 ms，约 1.4 倍。每刻发出的区块数
  从 20.0 到 79.1，客户端每秒收到的字节从 0.33 MB 到 4.98 MB，约 15 倍。
  `crowd-50` 的 tick max 19.528 ms 是五个场景里最高的单刻尖峰，比 200 人场景的
  10.631 ms 还高，这一份报告里的 p99 也因此偏高。
- **对上设计稿第 1.2 节的目标**：`tick p99 < 45 ms` 在所有场景都达到（最高 7.211 ms）。
  `抖动 < 2 ms` 没达到：jitter p50 在 3.452..4.107 ms、p99 在 4.719..4.981 ms，
  空服也有 4.020 / 4.719 ms，看起来是调度/睡眠精度而不是负载造成的。
  `单次 < 5 ms` 的「不顿挫」目标要看单次尖峰：idle 的 tick max 4.190 ms 之内，
  其余四个场景的 tick max 在 6.874..19.528 ms，都出现了超过 5 ms 的单刻。
  设计稿的「读盘 p95 < 100 ms」目前没有读盘，报告里的 `chunk_latency_ticks`
  量的是从进入待发送集合到写进出站缓冲的 tick 数，不是毫秒；不能和这个目标直接比。
- `chunk_latency_ticks` 有一处**计数对不上**：每个场景第一份 10 秒报告的 p95 是
  6 tick（首批区块入队后攒了几刻才发），之后各份报告的 p95 全是 0，但同期的
  `chunks_sent` 每刻仍有几十个区块（例如 fly-20 稳态约 49 个/tick）；`idle` 后两份
  报告没有发出区块，样本数为 0。汇总表里的 `chunk p95` 是按样本数加权的平均，
  只由有样本的报告决定：`idle` 是 6.000，`crowd-50` / `crowd-200` 约 4.36，
  `walk-50` / `fly-20` 更低是因为稳态报告里 0 的样本数更多。
  不能把它当成稳态的区块延迟读。这个疑点已记给主代理审查，本任务没有改服务端。

## 7. tick 节拍

> **2026-11-12 用户决定废弃精确节拍**：先睡再自旋、自旋上限和线程 QoS 开关、
> 以及 `BAMBOO_TICK_SLEEP` / `BAMBOO_TICK_SPIN_MAX_US` / `BAMBOO_TICK_QOS`
> 三个环境变量都已删除。第 5c 节是当时的对比数据，留作记录。

现在世界线程每刻结束只用 `thread::sleep` 睡到下一刻的截止时刻；系统提前唤醒时
补睡，返回时一定不早于截止时刻。落后时连着跑几刻追赶、不睡的逻辑保留。
没有可切换的策略，也没有线程优先级设置；设计稿第 12 节要求把 tick 线程绑到
性能核，这次没有做。

## 8. 区块交付限速前后（提交 `aad4851` / `95147fe` / `d1a4317`，2026-11-11 PST）

这一节量的是「交付了才发」这次改动的尖峰和稳态开销。提交 `aad4851` 把
Director 信箱改成每刻最多交付 N 个区块（默认 N=64，脚下 3×3 不受限）、
近的先交、收回也有上限；`95147fe` 加了测量入口，`d1a4317` 是这一节本身。
完整提交号依次是
`aad485178dcc7aa145b12913bf0cfb388986c218` /
`95147fefedf70ac3e8c9ed198654245eebca6639` /
`d1a4317994674b911990ee56b4297b6e0b7ef7b5`（文档修订 `97153a10`）。

### 新指标和阶段

报告里多了一个 `delivery` 阶段：以前 Director 的事件泵和交付/收回全算在
`inbox` 里，现在 `inbox` 只到票操作为止，之后单独一段。第二段多两个数量指标：

| 名称 | 含义 |
|---|---|
| `chunks_delivered` | 这一刻 region 收下的区块数；一个都没收也记 0 |
| `chunks_reclaimed` | 这一刻 region 交还的区块数；一个都没交还也记 0 |

这两个预算现在在 `bamboo.toml` 里：`deliveries_per_tick` / `reclaims_per_tick`，
缺省 64，`0` 表示不限（这一节用它复现改动之前的行为）；非法值记警告并回落缺省值。
`serve` 不读配置文件，用的是 `ServerConfig::default()` 里的同一组缺省值。

### 怎么测

- 进服那一刻和「从进服到收齐整个视野」：
  `cargo test --release -p mc-bamboo-game --lib measure -- --ignored --nocapture`
  （两个 `#[ignore]` 测量用例）。`measure_join_tick_and_view_latency` 把 0/16/64/256
  四个预算按正序、逆序交替跑七轮、预热两轮、量后五轮取中位数；每轮清零剖析器
  样本，所以 `delivery` 阶段只含进服这一刻。`measure_light_finish_cost` 单独量
  `finish_light_updates()` 的独占耗时。
- `fly-20` 稳态：`tools/mc-bamboo-loadtest` 的 `serve` 子命令，
  `BAMBOO_PROFILE=10 --max-players 500 --view-distance 8`，20 个假玩家
  `--pattern fly --layout spread --duration 30 --ramp 3`。**同一轮里按
  before/after/before/after 连续跑四次**（`0` 与 `64` 交替），每份服务端日志有
  3 份 10 秒报告，只统计在线峰值 ≥ 18 人的报告。剖析器每 10 秒清零样本，
  所以分位数不能跨报告精确合并，下面给的是各份报告的值和两个轮次的范围。
- 负载：同一台 Apple M4 Pro，测量期间机器上还有别的任务在编译，1 分钟平均
  负载 20.11 → 22.42；压测工具和服务端进程在同一台机器抢 CPU。tail 分位数
  因此只能在同一轮内对比，不能和历史基线比。

### 进服那一刻（release，视距 8，`T(8)` 共 329 个区块）

| 每刻上限 | 该刻总耗时 (us) | `delivery` 阶段 (us) | 发区块阶段 (us) | 该刻交付 | 收齐整个视野用了几刻 |
|---|---|---|---|---|---|
| 0（改之前，全交付） | 3 798 | 1.0 | 55.9 | 441 | 6 |
| 16 | 2 255 | 69.3 | 48.2 | 25 | 23 |
| **64（默认）** | **2 421** | **62.5** | **48.0** | **73** | **6** |
| 256 | 3 148 | 8.2 | 50.0 | 256 | 6 |

读法：

- 全交付（N=0）把 441 个盒子（含 11 圈生成依赖里的完工区块）在进服这一刻
  全插进 region，总耗时 3.8 ms；N=64 只插 73 个（64 + 玩家脚下 3×3 的
  9 个豁免），总耗时 2.4 ms，**尖峰降约 36%**，剩下的盒子留到之后 5 刻。
- N=64 时收齐整个视野仍是 6 刻，和全交付一样：瓶颈是客户端的批次确认和
  每刻 64 个的发送速率，不是交付速率。N=16 要 23 刻，说明下限明显偏小。
- `delivery` 阶段本身在 N=64 比 N=0 长（约 60 us），因为它每刻都要把信箱里
  剩下的几百个位置按到玩家的距离重排一次；这部分开销被「少插 368 个区块」
  省下的时间远远盖过。N=256 时信箱一轮就差不多排空，所以只有 8 us。
  **这是已知的可优化点**（信箱可以按距离增量维护），本任务没有改。
- 发区块阶段（编码第一批 9 个区块）在四种预算下都是 42..56 us，没变。

### `fly-20` 每刻耗时（两个轮次，各 3 份 10 秒报告）

`tick` 一列是 `tick_total` 的 p50 / p99 / 最大值（ms）；`delivery` 是交付阶段
的 mean / p99 / 最大值（ms）；`交付/刻` 是 `chunks_delivered` 的 mean / max。

| 轮次 | 配置 | 报告 | tick p50 / p99 / max | delivery mean / p99 / max | 交付/刻 mean / max |
|---|---|---|---|---|---|
| 1 | before (0) | 1 | 1.573 / 4.194 / 6.101 | 0.002 / 0.006 / 0.038 | 13.6 / 441 |
| 1 | before (0) | 2 | 4.194 / 11.534 / 34.674 | 0.001 / 0.004 / 0.005 | 24.3 / 66 |
| 1 | before (0) | 3 | 8.389 / 20.972 / 26.162 | 2.578 / 11.534 / 13.551 | 36.1 / 108 |
| 1 | after (64) | 1 | 2.097 / 4.719 / 5.460 | 0.009 / 0.426 / 0.454 | 13.5 / 73 |
| 1 | after (64) | 2 | 4.194 / 8.389 / 14.343 | 0.001 / 0.004 / 0.019 | 24.4 / 64 |
| 1 | after (64) | 3 | 8.389 / 18.874 / 23.031 | 2.426 / 12.583 / 13.823 | 36.0 / 64 |
| 2 | before (0) | 1 | 1.573 / 4.194 / 5.569 | 0.002 / 0.007 / 0.015 | 13.5 / 441 |
| 2 | before (0) | 2 | 4.719 / 7.340 / 17.554 | 0.001 / 0.004 / 0.004 | 24.4 / 81 |
| 2 | before (0) | 3 | 9.437 / 20.972 / 26.588 | 2.920 / 15.729 / 16.734 | 36.1 / 103 |
| 2 | after (64) | 1 | 2.359 / 5.243 / 7.212 | 0.012 / 0.524 / 0.689 | 13.5 / 73 |
| 2 | after (64) | 2 | 5.243 / 8.389 / 15.372 | 0.001 / 0.006 / 0.006 | 24.2 / 64 |
| 2 | after (64) | 3 | 9.437 / 20.972 / 27.061 | 2.789 / 13.631 / 16.772 | 36.1 / 64 |

读法：

- 进服尖峰被削掉了：第一份报告里 `chunks_delivered` 的最大值从 441 降到 73，
  `tick_total` 最大值从 5.6..6.1 ms 降到 5.5..7.2 ms（在同一负载段内基本持平），
  但单刻交付量的尾部从 441 变成 73，正是这次改动要去掉的尖峰。
- 稳态（第二、三份报告）每刻交付的均值两种配置几乎相同（24.2..24.4 和
  36.0..36.1），`tick_total` 的 p50 也基本没变；改之前偶发的 81 / 103 / 108
  个/刻被夹到 64。也就是说限速只在尖峰那一刻生效，飞行途中不欠账。
- `delivery` 阶段在第三份报告里两种配置都是 2.4..2.9 ms 的均值，主要来自
  飞行途中大量区块改等级后 `finish_light_updates()` 和信箱重排，不是插入本身；
  两种配置的差别在噪声范围内。
- 第一份报告 `delivery` 的 p99 从 0.006 / 0.007 ms 升到 0.426 / 0.524 ms，
  是限速之后每刻重排剩余信箱的固定开销；它比省下的插入时间小一个数量级。

### 光照：`finish_light_updates()` 的独占耗时

信箱里有东西时仍按原做法强行把光照算完（没有改成别的）。在两个测量用例里
单独量它（release，已交付世界，改不同数量的方块后直接调用）：

| 改动方块数 | `finish_light_updates()` (us) |
|---|---|
| 0 | 0 |
| 1 | 5 |
| 32 | 20 |
| 256 | 102 |

飞行的第三份 10 秒报告里 `delivery` 均值 2.4..2.9 ms，其中光照只是几十到
几百微秒量级，主要成本是信箱重排和逐柱 `rebind_area`；**没有观察到光照独占
明显时间的场景**（最大 0.102 ms，对比单刻预算 50 ms），所以按任务要求保持
原做法，没有触发升级给主代理。

### N 的默认值和理由

**N = 64。** 理由：

1. 视距 8 时单个玩家进服要交付 441 个完工区块，全交付是 3.8 ms 的单刻尖峰；
   64 把它拆成 7 刻（第一刻 73 个，含 3×3 豁免），降到 2.4 ms，而收齐整个
   视野仍是 6 刻，和全交付一样，不增加玩家等待。
2. 16 太慢（23 刻才收齐），256 的进服尖峰还有 3.1 ms。64 是这批数据里
   唯一既削掉尖峰又不拖慢视野收敛的值。
3. 飞行稳态每刻新产生的交付请求均值 24..36 个，64 有一倍余量；
   20 名玩家飞行时 `chunks_delivered` 的 p99 贴到 64 但没有持续欠账。
4. 官方 `chunk_batch_received` 的发送速率上限也是 64 区块/刻，交付和发送
   用同一个数量级，不会出现「交了一大堆却发不出去」的积压。

---

## 9. 区块平面接进来之后的开销：先拆开，再修（2026-11-11 PST）

这一节回答「`fly-20` 的 tick 为什么从 1.0 ms 变成十几毫秒」。
`docs/profiling.md` 第 5c 节的 1.0 / 1.3 ms 是区块平面之前、机器安静时的
数字；第 8 节的 4.2–8.4 ms 量的时候机器上还有编译任务，两者口径不同。
下面全部是**同一轮里 old,new,old,new 交替跑**的，两台进程在同一台机器上、
测量期间不编译（1 分钟平均负载 1.9–3.0），用 `run-baseline.sh` 的
`SKIP_BUILD=1`。旧代码是提交 `b99f8b5`（内容等于历史改写前的 `afe5bc0`），
新代码见下面各表的提交号。旧代码没有子段仪表，所以子项只有新代码有。

### 9.1 每场景 tick（p50 / p99 / max，ms）

修之前：旧 `b99f8b5` 与「区块平面接完但还没优化」的
`65f95f7`…`a5b5fa4`（两棵树各自的 release 二进制，四场景各 60 s，
`BAMBOO_PROFILE=10`；分位数是各份 10 秒报告按样本数加权的平均）：

| 场景 | 旧 1 | 新 1 | 旧 2 | 新 2 |
|---|---|---|---|---|
| idle | 0.393 / 0.656 / 1.464 | 1.267 / 2.753 / 8.159 | 0.344 / 0.699 / 1.162 | 1.398 / 2.929 / 7.627 |
| crowd-200 | 6.815 / 8.563 / 13.606 | 6.816 / 9.087 / 18.469 | 6.990 / 9.262 / 13.976 | 6.990 / 9.437 / 16.875 |
| walk-50 | 2.468 / 4.455 / 7.011 | 5.330 / 8.389 / 17.331 | 3.102 / 4.631 / 5.798 | 5.505 / 8.564 / 14.301 |
| fly-20 | 3.428 / 6.027 / 9.920 | 14.424 / 24.122 / 35.747 | 3.845 / 6.030 / 7.778 | 14.414 / 23.931 / 40.366 |

`fly-20` 比区块平面之前慢约 4 倍（`p50` 3.6 → 14.4 ms），`walk-50` 约 1.8 倍，
`crowd-200` 基本持平，`idle` 约 3.4 倍。`crowd-200` 不动、`fly-20` 一路恶化，
说明开销来自「走过的新区块」而不是玩家数。

修之后：旧 `b99f8b5` 与全部三项优化后的 `94d84d1`（同样 old/new/old/new）：

| 场景 | 旧 1 | 新 1 | 旧 2 | 新 2 |
|---|---|---|---|---|
| idle | 0.437 / 0.918 / 5.402 | 1.573 / 3.060 / 6.673 | 0.415 / 0.764 / 1.509 | 1.573 / 3.583 / 6.050 |
| crowd-200 | 6.641 / 9.088 / 11.415 | 6.816 / 9.437 / 10.635 | 6.641 / 9.437 / 12.860 | 6.553 / 9.262 / 10.834 |
| walk-50 | 3.146 / 4.981 / 10.481 | 5.765 / 8.649 / 15.381 | 3.298 / 5.505 / 10.149 | 5.764 / 8.823 / 12.975 |
| fly-20 | 3.866 / 6.203 / 9.804 | 9.783 / 15.901 / 26.407 | 4.085 / 6.728 / 15.470 | 9.958 / 15.551 / 34.671 |

`fly-20` 的 `p50` 从修之前的 14.4 降到 9.9 ms、`p99` 从 24.0 降到 15.7 ms，
相对区块平面之前仍慢约 2.5 倍（`p50`）/ 2.5 倍（`p99`）。`walk-50` 和
`crowd-200` 基本没变（这两项的开销本来就不在收回路径上）。

### 9.2 子项拆分（`fly-20` / `walk-50`，稳态报告的 mean / p99，ms）

修之前（提交 `51ec6c8`，`fly-20` 1002 tick、`walk-50` 1001 tick）：

| 子项 | fly-20 mean / p99 | walk-50 mean / p99 |
|---|---|---|
| `ticket_update` | 0.896 / 2.228 | 0.146 / 0.839 |
| `director_events` | 0.171 / 0.446 | 0.029 / 0.282 |
| `director_ack` | 6.312 / 12.409 | 0.002 / 0.018 |
| └ `pristine_check` | 6.274 / 12.046 | 0 / 0 |
| `delivery_light_finish` | 0.000 / 0.002 | 0.001 / 0.003 |
| `deliver_storage` | 0.361 / 0.946 | 0.068 / 0.524 |
| `deliver_tables` | 0.560 / 1.016 | 0.028 / 0.242 |
| `reclaim_storage` | 0.257 / 0.507 | 0 / 0 |
| `reclaim_ticks` | 0.001 / 0.002 | 0 / 0 |
| `reclaim_block_entities` | 0.000 / 0.001 | 0 / 0 |
| `reclaim_tables` | 0.116 / 0.202 | 0 / 0 |
| `reclaim_entities` | 0.001 / 0.001 | 0 / 0 |
| `levels_update` | 0.804 / 1.856 | 0.071 / 0.505 |
| `mail_sort` | 0.010 / 0.037 | 0.001 / 0.009 |
| `return_boxes` | 0.002 / 0.004 | 0 / 0 |
| `encode_body` | 0.231 / 0.612 | 0.033 / 0.220 |
| `make_frame` | 0.036 / 0.108 | 0.006 / 0.043 |
| `compress_frame`（连接任务，不计入 tick） | 0.875 / 2.883 | 0.105 / 0.734 |

父阶段同期：`delivery` 7.1 ms、`inbox` 3.8 ms、`random_ticks` 5.0 ms
（旧代码 3.0 ms）、`chunk_sending` 0.65 ms（旧 0.58 ms）。
注意票表更新和大部分交付发生在 `sync_player_tickets`，计在 `inbox` 里；
`delivery` 这个 lap 只覆盖刻尾的 `host.tick()`，所以**比子项要看 `inbox` +
`delivery` 两个父阶段**。`summarize.py` 从这一版起把 `sub-phases` 单独解析，
不再混进 `top-3 phases`。

每刻数量（`fly-20`）：`loaded_chunks` 从 1.3k 一路涨到 21.9k，
`chunks_reclaimed` 20 → 64 个/刻（贴着当时的固定上限），
`parked_chunks` 全程 0（收回的盒子都被判「原样」丢掉了）。

**最大的一项不在原先猜的四个嫌疑里**：`ChunkBundle::is_pristine()` 每次收回
都把整柱打包成磁盘格式（`ChunkColumnParts::read_from`：24 个方块段重新打包、
26×2 段光照 clone）再逐项比模板，占 6.3 ms/tick、p99 12 ms，且随已加载
区块数单调涨到 15 ms/tick。其它几项：票表传播 0.9 ms、档位表 0.8 ms、
压缩 0.9 ms（不计入 tick）、交付存储/各表 0.9 ms、收回 0.4 ms、
编包体 0.23 ms。原先怀疑的「扫整条计划刻队列」实测 0.001 ms，
「信箱全量重排」0.01 ms，「每个区块各编一遍包体」0.23 ms。

### 9.3 修了哪几项，修完的数字

| # | 提交 | 内容 | 同轮交替量到的变化（`fly-20`） |
|---|---|---|---|
| 1 | `5770ffb` | 判原样改成「记着有没有被写过」：盒子带来源标记，`ChunkStore` 记插入后的方块/光照版本号，取出时只比版本号；调试构建仍断言旧的逐项比较一致 | `p50` 15.2/15.5 → 10.2/10.5 ms；`pristine_check` 6.3 → 0.001 ms；`director_ack` 6.3 → 0.05 ms；`delivery` 5.8 → 0.5 ms；`walk-50` 无变化 |
| 2 | `71252b7` | 收回上限从固定 64 改成 `max(配置上限, 积压/20)`，加 8 人每刻跨一区块的边界测试（固定上限会留下 1393 个积压） | `fly-20` 的 `p50`/`p99` 在同轮噪声内；意义是给 `loaded_chunks` 一个上界 |
| 3 | `94d84d1` | `TickLevels` 的成员查询换快速哈希集合（有序集合仍保留给遍历/测试），档位表和受影响中心也换哈希；`Director::drive` 用 `pending.range` 找新任务 | `levels_update` 0.95 → 0.38 ms，`inbox` 3.5–3.6 → 3.0–3.2 ms；`p50` 10.3/10.4 → 10.1/10.0 ms |

第 2 项后来又改过一次：`71252b7` 的实现是信箱每被处理一次就按当时的积压重新
算一份额度，一刻之内会把积压全部收光，等于没有上限。现在是整刻的上限
（`docs/performance-optimizations.md` 第 7c 节）。上表和 9.4 节的数字是在
`71252b7` 那一版上量的，改成整刻上限之后没有重新量；`fly-20` 每刻新排进来的
收回请求在 64 以下，两种实现在这个场景里收回的个数相同。

`random_ticks` 后来又做了一项（每个区块只问一次哪几段要 tick），`fly-20` 从
6.4–6.8 ms 降到 4.7–4.8 ms，见 `docs/performance-optimizations.md` 第 7d 节。
本节其余的数字都是那之前量的。

按任务要求「没有可测收益就撤掉」，这几项没有做：票表等级传播（实测 0.9 ms，
但 `ticket-oracle java` 逐步比完整等级表，风险高，这次不做）；
收回时扫计划刻队列（0.001 ms）；每区块包体各编一遍（0.23 ms）；
信箱全量重排（0.01 ms）；压缩（0.9 ms 但在连接任务里，不计入 tick）。

### 9.4 已加载区块数、内存、以及没修的部分

`fly-20` 的 `loaded_chunks` 在 60 s 的基线里从 1.3k 涨到 21.6k，最后一份
10 秒报告的均值仍在爬（21.6k）。另跑一次 150 s 的 `fly-20`：
~21.8k 之后不再增长（15 秒一份报告，后 6 份依次
20.6k / 21.8k / 21.8k / 21.8k / 21.8k / 21.8k），所以**是稳定的，不是无限涨**；
下限来自票表的 11 圈生成依赖加上 20 名分散玩家各自的视野，不是收回欠账
（自适应上限生效后 `chunks_reclaimed` 的均值 50、p99 120，已经超过旧的固定 64）。

进程 RSS（`ps rss`，场景时长一半时，单位 KiB）：

| 场景 | 旧 1 | 旧 2 | 新 1（修前） | 新 2（修前） | 新（修后） |
|---|---|---|---|---|---|
| idle | 29 568 | 29 392 | 53 728 | 53 312 | 51 840 |
| crowd-200 | 62 704 | 62 432 | 90 256 | 88 912 | 86 864 |
| walk-50 | 49 568 | 50 080 | 111 184 | 111 824 | 110 864 |
| fly-20 | 134 880 | 136 928 | 627 248 | 624 048 | 622 048 |

`fly-20` 的 RSS 从约 135 MB 涨到约 622 MB，和「每个已加载区块都有自己的一份
方块/光照数据、约 2.2 万个区块」同量级。三项优化都没降低它：这是区块各自
独立带来的内存代价，不是这次要修的时间问题。

没修、也不打算在这轮修的：

- `idle` 的 `p50` 从 0.39 ms 到 1.57 ms：全部来自 `random_ticks`
  （旧 0.270 / 0.254 ms，新 1.164 / 1.247 ms，几乎等于 tick 总耗时的差）。
  以前没改过的区块共用同一份模板、数据一直在缓存里；现在 441 个区块各有
  各的一份，随机刻遍历它们时缓存不命中变多。这是区块各自独立的必然代价。
- `fly-20` 的 `random_ticks` 从旧 3.0 ms 到新 5.9 ms，同理：每刻要问的
  区块集合随玩家移动不断变化，而且已加载集合大得多。把 `TickLevels` 的
  成员查询换成哈希集合之后这一项**没有变化**（5.89 → 5.90 ms），说明
  时间花在逐区块的随机刻逻辑和缓存不命中上，不在集合查找。
  **这一段的口径和第 10 节不同**：9 节量的是 7d 之前、当时机器上还有编译任务；
  第 10 节用计数确认了新旧两版 tick 的区块数完全相同（不是「集合变大」），
  并用安静窗口重新量了差距。「每刻要问的区块集合随玩家移动不断变化」描述的是
  集合内容变化，不是数量变化。
- `ticket_update` 0.9 ms / p99 2.2 ms（`fly-20` 子项里修完后的第三大项），
  见 `docs/performance-optimizations.md` 第 9 节。

第 10 节把这一节里「缓存不命中」的猜测用计数和子项坐实了：差距全在逐段 tick
内部的随机访问，不是区块数、不是 effects、不是视图构造的分配。

### 9.5 让原本走无限模式的 game 测试在已加载模式下也全过

`Harness::new` 读一次环境变量 `BAMBOO_TEST_LOADED=1`，把原本走「无限超平坦」
的整套测试改走已加载模式；默认仍是无限超平坦，正式代码和默认行为都没动。
两种模式现在都能全过：

```bash
cargo test -p mc-bamboo-game
BAMBOO_TEST_LOADED=1 cargo test -p mc-bamboo-game
```

两种模式都是 **816 passed / 0 failed / 4 ignored**（含 `command::official_tree`，
它需要 `target/vanilla/generated/reports/commands.json`；新工作树要从主仓库
`cp -R target/vanilla`）。调试构建、各跑两次取后一次的墙钟耗时：
无限模式 **34.1 s**，已加载模式 **33.7 s**（`lib` 单测内部 32.24 s / 32.46 s）。
两者在同一量级；机器上有别的编译任务时波动能到 10 s 以上，这组数不是基准测试。

#### 通用夹具：`Harness::ensure_loaded`

`Harness::ensure_loaded(&[ChunkPos])` 让测试用到的位置真的被加载：无限模式下直接
返回；已加载模式下对每个坐标走正式的 `TicketOp::Forced` 加票（不过期，区块会一直
在），由 Director 生成流水线交付，再按需要推进 tick 等交付预算把盒子发到 region。
它不绕过 Director、不往 `ChunkStore` 里塞柱子。用法是「先 ensure，再写/读方块、编帧、
取放区块」：

```rust
let mut server = Harness::new(8);
server.ensure_loaded(&[POS.chunk()]);
server.region().chunks.set_block(POS, block);
```

#### 修之前的 22 个失败

复现的是报告里的 **813 个执行、22 个失败、791 通过**（另有 4 个 ignore）。三类原因
和修法：

| 类别 | 个数 | 修法 |
|---|---|---|
| 假定任意坐标都隐式存在、直接写方块/方块实体 | 13 | `block_items` 的 11 个在公共的 `region_with()` 里 ensure `POS.chunk()`；`chunk_broadcast::changes_nobody_tracks_are_dropped` 在进服前 ensure 远处 (1000,-60,1000) 所在区块（玩家仍不在那儿，「没人跟踪」的前提不变）；`world::tests::new_player_receives_chunks_edited_before_it_joined` 在进服前 ensure 被改的 (1,1)，玩家才收得到非模板帧 |
| 直接对 store 做 `take_columns` / `insert_column`、光照传播或区块帧编码，位置没登记为已加载 | 8 | `region::column_tests` 的 7 个统一走新的 `harness()` 工厂（ensure 场景里的 `CHUNK` / `OTHER_CHUNK` 两个区块，12 个测试都用它，包括原先碰巧通过的 5 个）；`region::parking` 的那个在 `box_with_content` 之前 ensure 同一坐标 |
| 缓存/跟踪集合依赖「任何位置都算已加载」 | 1 | `chunk_encoding::cache::tests::the_cache_forgets_chunks_nobody_tracks`：旧视图和新视图的坐标都 ensure；旧断言 `bodies.len() == 0` 换成按模式算的精确条数（无限模式 0，已加载模式是新视图的 49 个区块各一份包体），并断言旧坐标一个不留、留下的都在新视图里 |

最后一类值得单独说：已加载模式下新视图的 49 个区块**每个都编一份自己的包体**
（无限模式下它们共用模板帧、不进 `bodies`），所以按总条数断言 0 只在无限模式成立。
按坐标检查「没人跟踪的都清掉」才是两种模式共同的语义；没有删断言，也没有放宽
到「随便剩几条都算过」。

三类都是「测试自己没交付区块」，不是已加载模式的行为错误；正式运行里区块由
Director 按 ticket 交付，`world/loaded_tests.rs` 里 30 多个已加载模式的测试
（含随机玩家走动、脚下 3×3、收回积压有界）本来就都通过。要不要把 `Harness::new`
的默认切到已加载模式，留给以后按这份耗时和覆盖情况决定。

---

## 10. 随机刻剩下的差距：先计数，再拆子项（2026-11-11/12 PST）

`docs/performance-optimizations.md` 第 7d 节补回了一半的开销：`fly-20` 的
`random_ticks` 从 6.4–6.8 ms 降到 4.7–4.8 ms，但仍比区块平面之前（3.0 ms）慢；
空服 0.69–0.75 ms 对 0.26 ms。这一节的目的是回答「是每个区块变贵了，还是 tick 的
区块变多了」，并把剩下的时间拆开。

**三个版本、三份二进制。** 旧是 `b99f8b5`（区块平面之前，另开一棵工作树、
自己的 `target`），新是 `ec68ced`（7d 合入之后，本任务的起点）。计数和子项用的是
只在临时构建里存在、没有提交的仪表（`rt_probe` 模块 + 包住全局分配器的计数器，
`BAMBOO_RT_PROBE=1` 打开）；计时对比用的是三份**没有任何仪表**的 release 二进制：
`b99f8b5`（旧）、`ec68ced`（新）、`423cd12`（新 + 一次尝试性的优化，见 10.5）。
仪表在测量结束后全部撤销，`b99f8b5` 那棵临时工作树也已删除。

**口径。** 除 10.5 外，这一节的数据都量于 2026-11-11/12 PST 的**非安静窗口**
（机器上还有别的任务在编译，1 分钟平均负载 3.5–5.5），且带临时仪表。
计数不受机器噪声影响；子项的绝对值会随整机状态成倍变化，**只看同一轮里新旧各项的
比例**，不和别的章节的 ms 混用。10.5 是安静窗口、干净二进制，见该节说明。
剖析器每 10 秒打一份报告并清零，下面的数是稳态报告按样本数加权的平均。
压测场景照 `run-baseline.sh`：`idle` 1 人 30 s、`fly-20` 20 人 60 s，
`--ramp 5`，视距 8、模拟距离 10、压缩阈值 256、离线模式、超平坦世界。

### 10.1 计数表（每刻）

两棵树都加了每刻计数：跑随机刻的区块、至少一段被 tick 的区块、被 tick 的段、
真的落到会随机刻的方块上的格子、收尾时效果的条目数与种类、以及每个区块的
方块世界视图构造时有没有分配（`Vec` 的容量、`HashMap`）、整个进程每刻的分配次数。

| 指标（每刻，稳态） | 旧 idle | 新 idle | 旧 `fly-20` | 新 `fly-20` |
|---|---|---|---|---|
| 跑随机刻的区块 | 361 | 361 | 7 220 | 7 210 |
| 至少一段被 tick 的区块 | 361 | 361 | 7 220 | 7 210 |
| 被 tick 的段 | 361 | 361 | 7 220 | 7 210 |
| 被 tick 的方块 | 68 | 67 | 1 354 | 1 351 |
| 效果条目总数 | 0 | 0 | 0 | 0 |
| 效果非空的区块 | 0 | 0 | 0 | 0 |
| 效果种类 | 无 | 无 | 无 | 无 |
| 世界视图里的 `Vec` / `HashMap` 容量分配 | 0 | 0 | 0 | 0 |
| 整个进程的全局分配次数 | 75 | 17 | 2 250 | 10 342 |

**区块数一模一样，不是 tick 的区块变多了。** 旧版按每名玩家半径
`min(模拟距离 10, 视距 8 + 1) = 9` 的方形；区块平面之后改成按 ticket 的模拟等级
（`crates/mc-bamboo-game/src/tick_levels.rs` 的 `random` 集合：模拟等级 ≤31、
加载等级 ≤32、3×3 已交付）。用官方 26.3 的字节码核对过：

- `ChunkMap.forEachBlockTickingChunk` 调的是
  `DistanceManager.forEachEntityTickingChunk`（`javap -c -p net.minecraft.server.level.ChunkMap`）；
- 后者遍历 `SimulationChunkTracker.chunks`，对每个等级满足
  `ChunkLevel.isEntityTicking`（≤31）的位置调 consumer
  （`net.minecraft.server.level.DistanceManager`）；
- `DistanceManager.addPlayer` 加的 `PLAYER_SIMULATION` 票等级是
  `max(0, ENTITY_TICKING_LEVEL(31) - simulationDistance)`，模拟距离 10 时是 21，
  扩散 10 圈后等级 ≤31 的正好是玩家周围半径 9 的方形；
- `ServerChunkCache.tickChunks` 里逐区块 tick 用的就是这个集合，加载等级还要 ≤32
  且 3×3 就绪；这些条件在超平坦压测里全都满足。

所以在这两个场景里，新旧两套判断给出的是同一个集合，**新版的口径符合官方**，
不需要改 gating。超平坦只有最底下一段有草，所以每个区块恰好 tick 一段。

**effects 全空、视图零分配。** 计数回答了上一轮没查的两件事：收尾搬的、析构的
不是效果内容（超平坦随机刻一个效果都不发），`World::new` 里两个 `Vec` 都是
`Vec::new()`、容量 0，构造时不碰堆。上一次尝试的「就地取结果」
（`random-tick-notes/finish-in-place.patch`）把 `_platform_memmove` 换成
`drop_glue<Outcome>`，没有可测收益，和这里的计数一致：搬的是空的 `Vec`
和 168 字节 `Outcome` 的栈上副本。

### 10.2 子项表

给 `random_ticks` 阶段加了六个互不重叠的子项，照 `profiler.rs` 现有
`SubPhase` 的写法：列集合、建这个区块的世界视图、降水/结冰的骰子、
问「哪几段要 tick」、逐段 tick（含方块自己的逻辑）、收尾（取结果、应用效果）。
仪表按子段累计纳秒，tick 结束时记作「这一刻合计」的一条样本，父阶段的 `lap`
不受影响。旧版没有位图，问的是逐段 `is_randomly_ticking_section`（24 次/区块），
新人问的是一次位图（2 次/区块，tick 完一段再问一次）。

下表是稳态 `mean`（ms/刻），括号是每区块纳秒。**带仪表、非安静窗口，只看新旧比例**：

| 子项 | 旧 idle | 新 idle | 旧 `fly-20` | 新 `fly-20` |
|---|---|---|---|---|
| 列区块集合 | 0.039 (108) | 0.015 (42) | 0.387 (54) | 0.053 (7) |
| 建世界视图 | 0.015 (42) | 0.014 (39) | 0.187 (26) | 0.190 (26) |
| 降水/结冰骰子 | 0.021 (58) | 0.036 (100) | 0.181 (25) | 0.380 (53) |
| 问位图 / 逐段问 | 0.281 (778) | 0.105 (291) | 3.769 (522) | 1.119 (155) |
| **逐段 tick（含方块逻辑）** | 0.092 (255) | 0.528 (1 463) | **0.646 (90)** | **3.101 (430)** |
| 收尾取结果 + 发效果 | 0.033 (91) | 0.042 (116) | 0.394 (55) | 0.469 (65) |
| 子项合计 | 0.481 | 0.740 | 5.564 | 5.312 |
| 父阶段 `random_ticks` | 1.021 | 0.893 | 12.666 | 7.157 |

父阶段与子项的差是每区块循环本身、以及旧版 24 次逐段问答里没被计进去的部分；
旧版差得多（idle 0.54、`fly-20` 7.10 ms）正是 7d 修掉的那一截。

### 10.3 剩下的时间在哪

计数固定了两版 tick 的区块数、段数、方块数完全相同，因此**全部差距都是单价**。
按子项：7d 把「问位图」从 3.77 降到 1.12 ms（`fly-20` 稳态，省 2.65 ms）、
列集合省 0.33 ms；但同一段里「逐段 tick」从 0.65 涨到 3.10 ms（多 2.45 ms），
天气骰子多 0.20 ms、收尾多 0.08 ms。净下来就是文档里的 1.7 ms 量级；
空服从 0.09 涨到 0.53 ms（+0.44 ms），对应 0.45 ms 的差距。

逐段 tick 里两版做的事逐位相同：每段 3 次 `block_random_pos` + 3 次 `tick_one`，
约 19% 的格子真的落到草方块上，草会读上面一格、读两次光照、再随机挑 4 个邻居
读方块。区别在 `ChunkStore::block`：区块平面之后是 `loaded_chunk()` 的一次哈希
查表，加上每个区块各自的一份 `Chunk` 和光照柱（几千到两万份，随机访问时缓存
不命中）；之前没改过的区块共用一份一直在缓存里的模板。这与
`random-tick-notes/sample-before.txt` 里 `tick_one` 约 430 个样本、
`ChunkStore::block` / `light_value` / `LightStorage::column` 是主要叶子一致。
`sample` 把时间记在收尾几条指令上，是别的停顿落在那里，不是搬大结构体。

父阶段 absolute 数（上表最后一行）受机器噪声影响很大，两轮同一配置能差到两倍；
「剩下的 1.7 ms / 0.45 ms」这两个数来自 7d 的历史测量，10.5 用干净二进制在
安静窗口里重新量了一次，以后者为准。

### 10.4 全局分配按阶段归类（历史口径；修过之后的当前值见 10.6）

这一节保留 2026-11-11/12 第一次计数时的原始数字，供和 10.1 的计数表、
10.5 的计时表对口径。计数里 `fly-20` 稳态整个进程的分配从 2 250 次/刻涨到
10 342 次/刻，多约 8 000 次。用同一个临时仪表按剖析器的 `lap` 边界给全局
分配计数记差分：

| 阶段（每刻分配次数，稳态） | 旧 idle | 新 idle | 旧 `fly-20` | 新 `fly-20` |
|---|---|---|---|---|
| `inbox`（含票表传播） | 1 | 1 | 6 | 5 129 |
| `delivery`（交付 / 收回） | 0 | 1 | 0 | 3 069 |
| `random_ticks` | 61 | 2 | 1 094 | 7 |
| `chunk_sending` | 5 | 5 | 481 | 1 422 |
| `views` / `player_misc` / 其它 | 5 | 5 | 108 | 108 |
| 合计 | 72 | 14 | 1 690 | 9 736 |

多出来的几乎全在 `inbox`（票表等级传播）和 `delivery`（区块交付/收回），
`random_ticks` 反而从 1 094 降到 7（7d 的位图去掉了逐段问答中反复查表的分配）。
`idle` 两版都只有几十次/刻，说明这些分配是「走过的新区块」带来的，
不是玩家数带来的。当时这一项只报告、没有改；7f 节压下了票表传播的分配，
交付/收回的分配在 10.6 节修掉。

### 10.5 安静窗口：三份干净二进制交替计时

2026-11-11 PST 20:12–20:22，机器上别的任务已暂停，`uptime` 负载
3.54 / 3.49 / 5.20（开始）→ 3.91 / 3.86 / 5.02（idle 段结束）→
3.60 / 3.79 / 4.99（fly-20 段开始）→ 4.87 / 4.40 / 4.79（结束）。
三份 release 二进制都在窗口之前编好，测量期间没有编译，每份都没有任何仪表。
同一轮里按 `old → new → skip → old → new → skip` 连续跑两轮：

- `old-clean`：提交 `b99f8b5`；
- `new-clean`：提交 `ec68ced`；
- `new-skip`：提交 `423cd12`，即在 `ec68ced` 上做一次尝试——随机刻的
  `effects` 为空时跳过 `send_effects`（空切片的函数体本来就是空操作，行为逐位不变）。

`idle` 30 s、`fly-20` 60 s，场景参数照 `run-baseline.sh`；只统计在线人数峰值
达到目标 90% 以上的报告，按样本数加权平均。RSS 是场景时长一半时 `ps -o rss=`。

| 场景 | 轮次 | 指标 | `old-clean` | `new-clean` | `new-skip` |
|---|---|---|---|---|---|
| idle | 1 | `random_ticks` mean (ms) | 0.171 | 0.838 | 0.783 |
| idle | 1 | tick p50 / p99 (ms) | 0.213 / 0.623 | 0.983 / 2.185 | 0.918 / 2.230 |
| idle | 1 | RSS (KiB) | 29 728 | 50 992 | 51 680 |
| idle | 2 | `random_ticks` mean (ms) | 0.214 | 0.629 | 0.691 |
| idle | 2 | tick p50 / p99 (ms) | 0.262 / 0.809 | 0.699 / 2.272 | 0.852 / 2.317 |
| idle | 2 | RSS (KiB) | 29 568 | 50 656 | 52 592 |
| `fly-20` | 1 | `random_ticks` mean (ms) | 2.303 | 3.823 | 4.149 |
| `fly-20` | 1 | tick p50 / p99 (ms) | 2.993 / 5.504 | 6.947 / 11.271 | 7.775 / 12.755 |
| `fly-20` | 1 | RSS (KiB) | 136 640 | 621 824 | 622 192 |
| `fly-20` | 2 | `random_ticks` mean (ms) | 2.263 | 4.298 | 3.688 |
| `fly-20` | 2 | tick p50 / p99 (ms) | 2.840 / 6.644 | 8.039 / 14.157 | 7.077 / 12.757 |
| `fly-20` | 2 | RSS (KiB) | 137 312 | 621 152 | 627 808 |

读法：

- **`new-skip` 没有可测收益，已撤掉**（`git revert 423cd12` → `abcf43f`，
  不改写历史）。两轮的方向相反：idle 0.838→0.783 / 0.629→0.691，
  `fly-20` 3.823→4.149 / 4.298→3.688，差异都小于同一版本两轮自身的波动
  （`new-clean` idle 差 0.209 ms、`fly-20` 差 0.475 ms），RSS 也在噪声里。
- **区块平面前后的随机刻差距以这一轮为准**：`fly-20` 的 `random_ticks`
  2.26–2.30 → 3.82–4.30 ms（+1.5–2.0 ms），idle 0.17–0.21 → 0.63–0.84 ms
  （+0.42–0.67 ms）。7d 节的 3.0 / 4.7–4.8 和 0.26 / 0.69–0.75 是
  **历史口径**：那批数在不同条件下量的，这次两版同比例下移（旧 3.0→2.3、
  新 4.7→3.8–4.3），像是机器状态或构建差异。**只有同一轮内的数可比，
  跨轮 / 跨章节的 absolute ms 不能直接相减。**
- 整刻的差比随机刻这一项大得多（`fly-20` tick p50 2.8–3.0 → 6.9–8.0 ms），
  其中还有 `inbox`（票表传播）、`delivery`（交付/收回）、`chunk_sending`
  这些区块平面其它阶段的开销；10.4 的分配归类也指向前两项。
  不要把它算到随机刻头上。
- RSS 从约 135 MB 涨到约 622 MB（`fly-20`），和 9.4 节的结论一致：
  每个已加载区块各有一份方块/光照数据，是内存代价，不是这次要修的时间问题。

### 10.6 交付和收回的堆分配：8 124 → 4 633 次/刻（2026-11-13 PST）

`docs/performance-optimizations.md` 7k 节把 `inbox` / `delivery` 的临时
`Vec` 和收回时多取的一份区块柱去掉了。计数仍用第 10.4 节那套临时仪表
（包住全局分配器、按 `lap` 边界和 `SubPhase` 记差分），不提交；压测场景、
机器和 `fly-20` 的报告口径不变。**不是安静窗口**，机器上有别的编译任务；
分配次数不受机器负载影响，但每份 10 秒报告覆盖的已加载区块数随飞行距离
继续增长，所以下面同时列倒数第二份和最后一份报告，不能把两者当重复样本。

| 每刻分配次数（`fly-20` 稳态，倒数第二 / 最后一份 10 秒报告） | 改之前 | 改之后 |
|---|---:|---:|
| 整个进程 | 7 032 / 8 124 | 4 023 / 4 633 |
| `inbox`（含票表传播） | 3 776 / 4 320 | 2 980 / 3 401 |
| `delivery`（交付 / 收回） | 2 439 / 2 985 | 263 / 419 |
| `chunk_sending` | 731 / 734 | 702 / 734 |
| `random_ticks` / `entities` | 1 / 1 | 1 / 1 |
| `views` / `player_misc` / `entity_sync_and_tracking` / 其它 | 70 / 70 | 70 / 70 |

剖析器子段（每刻分配次数，同一对报告）：

| 子段 | 改之前 | 改之后 |
|---|---:|---:|
| `director_events`（Director 处理事件、派任务、写信箱） | 3 123 / 3 237 | 2 514 / 2 874 |
| `ticket_update` | 102 / 109 | 86 / 96 |
| `deliver_storage` | 264 / 273 | 231 / 264 |
| `reclaim_storage` | 2 311 / 3 193 | 158 / 263 |
| `director_ack` | 268 / 315 | 136 / 179 |
| `encode_body` / `make_frame` | 438 / 97；440 / 98 | 414 / 92；440 / 98 |
| `mail_sort` / `levels_update` / `return_boxes` | 11 / 77 / 1；17 / 83 / 1 | 7 / 73 / 0；11 / 78 / 0 |

降幅最大的两项是收回时 `unload` 把 `take_columns` 已经组装好的盒子又取了
一份直接丢掉（约 2 000–2 800 次/刻），以及每次事件新建的效果、事件和任务
编号列表（约 1 000 次/刻）。剩下的主要分布在每交付/收回一个区块时各张表
的 `BTreeMap` 节点、模板盒子的克隆和区块包的编码，都是每块固有的一次分配。
`ticket_update` 里的约 100 次是票表每次 `run_updates` 的两张变化列表和
Director 消费它们时的几张表，见 7f 和 7k 节；`chunk_sending` 的约 730 次是每块
包体和帧的字节缓冲，按内容共享、不能跨块复用。

后来把票表块池从严格固定上限改成「近 64 轮峰值 + 32 MiB/平面硬上限」
（见 7k 节），带仪表重测末两份报告是 4 619 / 4 919 次/刻，
`inbox` 3 401 / 3 614、`delivery` 403 / 486；和上表在负载噪声内一致，
`ticket_alloc_count 200 100` 则回到 2.3 次分配/更新。

## 11. 区块计算池（`chunk_worker_threads`，2026-11-13 PST）

设计和实现见 `world-model-design.md` 5.3.1。这里量两件事：慢生成器挪到池子之后
世界线程是不是不再被拖慢，以及真实的超平坦生成和编解码用池子之后有没有变慢。

环境同 5a 节（Apple M4 Pro，release，`fly-20`：20 名假玩家飞行、`spread` 布局、
视距 8、`BAMBOO_PROFILE=10`、`--ramp 5`），每组 6 份 10 秒报告。服务端用
`bamboo-loadtest serve --chunk-worker-threads N`（`run-baseline.sh` 里是 `CHUNK_THREADS`）。
「假生成器」是 `BAMBOO_FAKE_GEN_DELAY_US=5000`：超平坦每个区块多睡 5 ms。

### 11.1 第一轮（安静窗口，提交 `021a26f`，池子还没有在途上限）

| 组 | 设置 | tick p50 / p95 / p99 / max (ms) | lateness p50 / p99 | inbox 平均 (ms) | 发出区块/刻 | 池子在途平均 | `chunk_latency_us` p95 |
|---|---|---|---|---|---|---|---|
| a | 假生成器，0 线程（内联） | 6.885 / 737.516 / 992.666 / 3003.310 | 640.3 / 1687.6 | 147.5 | 63.6 | 0 | 2 304 |
| b | 假生成器，4 线程 | 8.388 / 12.845 / 14.505 / 30.957 | 7.4 / 9.6 | 4.9 | 35.9 | 12 136 | 9 437 184 |
| c1 | 真实超平坦 + 世界目录，0 线程 | 9.347 / 12.581 / 13.978 / 27.707 | 9.2 / 9.4 | 3.41 | 52.2 | 0 | 512 |
| d1 | 同上，4 线程 | 9.260 / 12.669 / 13.980 / 35.511 | 8.7 / 9.4 | 3.39 | 52.1 | 54 | 512 |
| c2 | 同 c1（第二遍） | 9.087 / 12.581 / 13.631 / 30.206 | 8.7 / 9.4 | 3.30 | 52.1 | 0 | 512 |
| d2 | 同 d1（第二遍） | 8.822 / 12.491 / 13.977 / 28.995 | 9.0 / 9.4 | 3.14 | 52.2 | 55 | 576 |

c、d 两组交替跑。

- **慢生成器挪出了世界线程**：内联时整批生成算在票更新那一刻里（`inbox` 平均 147 ms，
  p95 737 ms，最长一刻 3 s，节拍完全跟不上）；用 4 线程后 tick p95 12.8 ms，
  和不加延迟的 c、d 组同一水平，tick 不再随生成变慢。
- 代价是吞吐：4 线程 × 5 ms 每秒最多生成约 800 个区块，跟不上 20 人飞行的需求，
  区块延迟到了秒级，发出的区块从 63.6 降到 35.9/刻。这是假生成器本身太慢，
  不是池子的问题；但它暴露了池子队列没有上限（在途平均 1.2 万个），见 11.2。
- **真实超平坦没有变慢**：c、d 两组的 tick、区块延迟、发出的区块数都在噪声范围内。
- **c、d 两组只量到了生成走池子，没量到编解码**：这个场景里玩家飞走后收回的区块
  都是原样（pristine），直接丢掉，盘上一个区块文件都没写（世界目录里只有玩家存档），
  也就没有读盘解析。编解码另外用 11.3 的基准量。

### 11.2 加上在途上限之后（提交 `fc97c82`，**不在安静窗口**）

池子里同时最多放「线程数 × 4」个任务，其余留在宿主的待办表里按距离补进去，
撤票直接丢。重跑 a、b 两组；这时机器上还有别的编译和测试在跑（开始时 1 分钟
平均负载 12.3，结束时 5.1），数字有噪声，只看量级。

| 组 | 设置 | tick p50 / p95 / p99 / max (ms) | inbox 平均 (ms) | 发出区块/刻 | `compute_in_flight` 平均 | `compute_backlog` 平均 | `chunk_latency_us` p50 / p95 |
|---|---|---|---|---|---|---|---|
| a2 | 假生成器，0 线程 | 20.325 / 649.939 / 1228.431 / 3226.239 | 118.6 | 49.2 | 0 | 0 | 288 / 2 359 296 |
| b2 | 假生成器，4 线程 | 8.355 / 13.895 / 14.682 / 24.500 | 5.9 | 30.4 | 16.0 | 12 442 | 3 932 160 / 5 242 880 |

- 池子里的在途数恒为 16（4 线程 × 4），积压都在宿主的待办里，可以按玩家的新位置
  重排、撤票时直接丢掉。区块延迟 p95 从 9.4 s 降到 5.2 s（同样有噪声）。
- 假生成器的总吞吐没变，所以待办仍有 1.2 万：生成慢于需求时积压是必然的，
  上限只是让积压留在能重排、能丢的地方。
- 世界线程这一侧和 11.1 一样：tick p95 13.9 ms，不随生成变慢。

### 11.3 编解码基准（**不在安静窗口**）

`cargo test --release -p mc-bamboo-game --lib codec_throughput -- --ignored --nocapture`：
512 个改过方块的区块（几层石头里散着四种方块，平均每个 22 838 字节未压缩 NBT），
序列化和解析各跑一批。「世界线程」是提交任务加收回执的时间（池子的等待不算，
正式运行时世界线程不等，下一刻开头才收）；「墙钟」是这一批全部做完的时间。
连跑两遍，两遍相差不到 3%，下表是第一遍。

| | 内联：世界线程 = 墙钟 | 4 线程：世界线程 | 4 线程：墙钟 |
|---|---|---|---|
| 序列化 | 92.0 ms（179.6 µs/区块） | 0.1 ms | 27.4 ms（53.4 µs/区块） |
| 解析 | 261.5 ms（510.7 µs/区块） | 0.2 ms | 72.6 ms（141.9 µs/区块） |

- 世界线程上的编解码时间基本归零；4 线程的吞吐是内联的 3.4–3.6 倍。
- 解析一个改过的区块约 0.5 ms，比 `world-model-design.md` 5.4 估的「读盘每个 1.5 ms」里的解析部分小；
  压缩/解压在 IO 线程，不在这张表里。
- 这张表只量解析 / 序列化，不含 `Generate` 阶段；正式配置下 `chunk_worker_threads`
  默认仍是 0（内联），打开池子时 `Read` 仍在 IO 线程、`Assemble` 仍内联
  （`world-model-design.md` 5.3.1）。世界生成到噪声阶段已有纯函数和 `chunkgen` oracle，
  但还没接进 Director 的 `Generate` 阶段，所以这里量到的生成仍只是超平坦模板或假延迟。

（2026-11-14 按实现更新：`docs/world-model-design.md` 5.3.1、`crates/mc-bamboo-game/src/chunk_jobs.rs`、`docs/worldgen.md`「还没做」；合并提交 `082a7c9`、`ae76868`）

---

## 12. 重负载基线与按区块的三阶段耗时（多区域 tick 第 0 步，2026-11-16）

这一节回答 `docs/multi-region-tick-design.md` 第 7 节第 0 步的问题：计划刻、方块事件、
方块实体三个阶段在一刻里到底占多少，值不值得把它们按「单元」并行。前面 5–11 节的场景里
没有红石机器，一刻只有几毫秒，量不出方块侧阶段的份额。

### 12.1 怎么测

**场景。** `tools/mc-bamboo-loadtest/src/scenario.rs` 用 `mc-bamboo-hit-rate` 的九台机器
（中继器时钟、侦测器时钟、活塞门、红石线阵列、漏斗链、物品分类机、比较器阵列、
互质时钟汇合、熔炉阵列），世界内容完全由固定构造函数和固定网格决定，不用手工存档、
不启动真实的 Minecraft 服务端或客户端。九台机器按编号轮换，每台都带自己的周期输入
（翻红石块 / 往源头箱子补物品），各机输入相位错开，避免同一种机器在同一刻一起翻转造成
人为尖峰。

| 场景 | 机器 | 布局 | 假玩家 | 世界 |
|---|---|---|---|---|
| `spread-4` / `spread-16` / `spread-64` | 4 / 16 / 64 | 网格间距 6 个区块；机器最宽占 2 个区块，中间空 4 个区块 | 1 人站立 | 超平坦 |
| `big-16` / `big-64` | 16 / 64 | 网格间距 24 格，机器连成一片（对照组，分不出单元） | 1 人站立 | 超平坦 |
| `spread-16-players` | 16 | 同 `spread-16` | 50 人出生点附近游走 | 超平坦 |
| `normal-20-walk` / `normal-20-fly` / `normal-50-walk` / `normal-50-fly` | 0 | — | 20 / 50 人走或飞，`spread` 布局 | `level-type=normal`，固定种子 `20261116` |
| `genload-none` / `genload-mid` / `genload-heavy`（2026-11-28，D0） | 0 / 9 / 18 | 普通地形上先铺一块石头平台再摆九台机器（紧凑网格），另用 `/summon` 放 0 / 150 / 700 只有 AI 的生物 | 20 人 `fly` + `spread`，一直飞进没生成过的地形 | `level-type=normal`，固定种子 `20261116` |

`genload-*` 是「真实刻负载 + 持续生成」场景：先按 `normal-*` 的做法强制生成出生点 21×21 个
真实地形区块、打出 `bench scenario ready` 再放人，之后飞行假玩家持续触发新区块生成。三档的
机器 / 生物数由站着不动时的整刻 p50 校准（≈10 / ≈35 ms 目标，实测见
`docs/performance-optimizations.md` §37）。它和 `normal-20-fly` 共用飞行假玩家；D0 顺带修了
飞行高度（原来固定 `-52`，normal 地形地表约 y=70，会被「moved too quickly」拉回、走不出
出生区）。一键脚本 `run-genload.sh` 用 `--director-mode` 交替跑 `tick` / `thread`（`MODES` 可改），
`ISLANDS=0`（缺省）是单岛分离驱动，`ISLANDS=default` 用服务端缺省的多岛 + 混合驱动；
汇总表里 `thread` 档有「收回等待」一列。混合驱动下 `chunks_delivered` 按岛交回时的信箱计数算，
迟到的岛在自己线程上收下的交付也算进去。

整片区域通过正式的 `TicketOp::Forced` 票加载（不是无限超平坦退化模式）：分散场景
加载 441 / 921 / 2745 个区块，连片场景 441 / 569 个，机器之间的区块也加载着，
所以是**一片连通的已加载区域**。`normal` 场景先按种子派生的出生点强制生成
21×21 = 441 个真实地形区块，脚本等服务端打出 `bench scenario ready` 才放人；不这么做的话
量到的是世界生成的排队（`inbox` 曾占 92%），不是真实地形下的 tick。
12.3 表里 normal 场景的「已加载区块」是 625（441 个强制区块加上假玩家自己带来的票），
不是只加载了预生成的那片。

**计时。** `BAMBOO_PROFILE_CHUNKS=1` 打开剖析器的按区块统计（默认关）：
三个阶段的驱动循环本来就会发 `Observation::TriggerBegin` / `TriggerEnd`，
`RegionLevel::observe` 把它们按触发位置所在的区块累加纳秒，报告末尾多一段
`chunk-phases`，一行一个区块：`chunk <x> <z> <计划刻ns> <方块事件ns> <方块实体ns>`。
开关关着时 `RegionLevel` 不挂这个钩子，世界循环只多三次 `Option` / 布尔判断；
阶段顺序、方块逻辑、存储结构都没动。`setup` 和每刻的输入回调用 `WorldConfig` 上一个
`#[doc(hidden)]` 的压测钩子挂在 `inbox` 阶段（收包之后、计划刻之前），
它的耗时算进 `inbox`，**不算进三个方块侧阶段**。开关默认 `None`，正式服务端从不安装。

红石缓存打开时驱动会套 `Recording` 包装，它不转发 `observe`，所以这两个开关不要一起用；
本次测量全部用默认的缓存关闭状态。

**复现。**

```bash
CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release -p mc-bamboo-loadtest
PORT=25990 PROFILE_SECS=10 ROUNDS=3 \
    tools/mc-bamboo-loadtest/run-heavy.sh /tmp/bamboo-heavy
# 只跑其中几个场景：把场景名列在结果目录后面
PORT=25990 ROUNDS=3 tools/mc-bamboo-loadtest/run-heavy.sh /tmp/bamboo-heavy spread-64 big-64
# 原始剖析报告在 <结果目录>/<场景>/round-N/server.log，汇总在 heavy-summary.json
python3 tools/mc-bamboo-loadtest/summarize-heavy.py /tmp/bamboo-heavy
```

每个场景跑 3 轮、每轮 60 秒、每 10 秒一份报告并清零；汇总脚本只统计
「场景已搭好 + 在线人数达到目标 90% + 已加载区块达到本轮峰值」的稳态报告，
先在同一轮内部按样本数加权算平均和占比，再取 3 轮的中位数。
剖析器的分位数落在对数直方图桶下界，是偏保守的估计（第 2 节）。

**测量时机器不空闲。** 这台机器上同时有别的代码任务在编译：开始时 1 分钟平均负载
19.6 / 29.4 / 41.7，中途峰值到 105，结束时 12.7 / 21.1 / 29.1。绝对毫秒数噪声大，
**占比和同一轮内的相对量才是主证据**，跨轮 / 跨章节的绝对 ms 不能直接相减。
`spread-64` 的 tick p99 到 50 ms（20 TPS 的预算），是红石线阵列每 12 刻一次的全片重算
和整机负载叠加出来的，不代表这台机器在空闲时能复现。

### 12.2 tick 和三阶段合计

| 场景 | tick p50 / p95 / p99 (ms) | tick 平均 (ms) | 三阶段合计 (ms) | 占一刻 |
|---|---|---:|---:|---:|
| spread-4 | 0.341 / 7.752 / 14.470 | 1.303 | 0.846 | 66.8% |
| spread-16 | 1.507 / 13.001 / 17.618 | 3.249 | 1.804 | 56.1% |
| spread-64 | 10.486 / 36.913 / 50.327 | 15.352 | 7.601 | 48.9% |
| big-16 | 1.939 / 16.779 / 21.393 | 3.888 | 2.216 | 57.0% |
| big-64 | 3.672 / 26.006 / 29.364 | 7.825 | 5.344 | 68.8% |
| spread-16-players | 1.834 / 13.003 / 16.145 | 3.433 | 1.589 | 46.8% |
| normal-20-walk | 1.324 / 1.887 / 3.300 | 1.406 | 0.008 | 0.6% |
| normal-20-fly | 0.970 / 2.202 / 2.621 | 1.326 | 0.008 | 0.5% |
| normal-50-walk | 1.036 / 1.678 / 2.281 | 1.188 | 0.006 | 0.5% |
| normal-50-fly | 1.337 / 2.884 / 4.299 | 1.698 | 0.007 | 0.3% |

**耗时最多的六个阶段**（每格是「平均 ms（占一刻的百分比）」）：

| 场景 | scheduled_ticks | block_events | block_entities | random_ticks | light_updates | inbox |
|---|---:|---:|---:|---:|---:|---:|
| spread-4 | 0.840 (65.9%) | 0.002 (0.1%) | 0.003 (0.3%) | 0.239 (18.4%) | 0.110 (8.5%) | 0.052 (4.3%) |
| spread-16 | 1.714 (52.7%) | 0.003 (0.1%) | 0.096 (2.9%) | 0.493 (15.2%) | 0.777 (23.8%) | 0.119 (3.7%) |
| spread-64 | 7.283 (47.0%) | 0.010 (0.1%) | 0.308 (2.0%) | 1.977 (12.7%) | 5.225 (32.6%) | 0.688 (4.5%) |
| big-16 | 2.102 (54.1%) | 0.004 (0.1%) | 0.110 (2.8%) | 0.303 (7.8%) | 1.118 (28.8%) | 0.185 (4.6%) |
| big-64 | 5.146 (65.8%) | 0.006 (0.1%) | 0.193 (2.5%) | 0.197 (2.5%) | 1.971 (25.2%) | 0.253 (3.2%) |
| spread-16-players | 1.507 (43.9%) | 0.003 (0.1%) | 0.079 (2.2%) | 0.436 (12.7%) | 0.602 (17.5%) | 0.469 (13.6%) |
| normal-20-walk | 0.004 (0.3%) | 0.001 (0.1%) | 0.003 (0.2%) | 0.838 (58.9%) | 0.001 (0.1%) | 0.434 (31.2%) |
| normal-20-fly | 0.004 (0.3%) | 0.001 (0.1%) | 0.003 (0.2%) | 0.634 (47.0%) | 0.001 (0.1%) | 0.571 (44.3%) |
| normal-50-walk | 0.002 (0.2%) | 0.001 (0.1%) | 0.003 (0.2%) | 0.515 (43.4%) | 0.001 (0.1%) | 0.493 (41.4%) |
| normal-50-fly | 0.003 (0.1%) | 0.001 (0.1%) | 0.002 (0.1%) | 0.477 (28.4%) | 0.001 (0.1%) | 1.029 (59.8%) |

**其余阶段**（每格是「平均 ms（占一刻的百分比）」）：

| 场景 | delivery | weather_and_time | entities | player_misc | views | block_change_broadcast | entity_sync_and_tracking | chunk_sending | flush | tick_tail |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| spread-4 | 0.004 (0.3%) | — | 0.002 (0.2%) | 0.008 (0.7%) | — | 0.007 (0.5%) | 0.002 (0.2%) | 0.008 (0.6%) | 0.005 (0.4%) | — |
| spread-16 | 0.005 (0.2%) | — | 0.003 (0.1%) | 0.017 (0.5%) | — | 0.009 (0.3%) | 0.003 (0.1%) | 0.008 (0.3%) | 0.006 (0.2%) | — |
| spread-64 | 0.007 (0.0%) | 0.001 (0.0%) | 0.003 (0.0%) | 0.046 (0.3%) | — | 0.023 (0.1%) | 0.003 (0.0%) | 0.010 (0.1%) | 0.009 (0.1%) | — |
| big-16 | 0.006 (0.2%) | 0.001 (0.0%) | 0.003 (0.1%) | 0.015 (0.4%) | — | 0.017 (0.4%) | 0.003 (0.1%) | 0.011 (0.3%) | 0.010 (0.2%) | — |
| big-64 | 0.003 (0.0%) | — | 0.001 (0.0%) | 0.011 (0.1%) | — | 0.032 (0.4%) | 0.002 (0.0%) | 0.006 (0.1%) | 0.006 (0.1%) | — |
| spread-16-players | 0.004 (0.1%) | — | 0.005 (0.1%) | 0.026 (0.7%) | 0.003 (0.1%) | 0.017 (0.5%) | 0.066 (1.9%) | 0.179 (5.1%) | 0.040 (1.2%) | 0.001 (0.0%) |
| normal-20-walk | 0.006 (0.4%) | — | 0.004 (0.3%) | 0.024 (1.7%) | 0.001 (0.1%) | 0.002 (0.2%) | 0.019 (1.5%) | 0.054 (3.8%) | 0.015 (1.1%) | — |
| normal-20-fly | 0.006 (0.4%) | — | 0.004 (0.3%) | 0.021 (1.5%) | 0.001 (0.1%) | 0.002 (0.1%) | 0.019 (1.4%) | 0.040 (3.0%) | 0.013 (1.0%) | — |
| normal-50-walk | 0.005 (0.4%) | — | 0.004 (0.4%) | 0.026 (2.2%) | 0.001 (0.1%) | 0.002 (0.2%) | 0.054 (4.4%) | 0.059 (5.0%) | 0.021 (1.7%) | — |
| normal-50-fly | 0.004 (0.2%) | — | 0.004 (0.2%) | 0.024 (1.4%) | 0.001 (0.1%) | 0.002 (0.1%) | 0.052 (3.0%) | 0.065 (3.8%) | 0.033 (1.9%) | — |

| 场景 | 忙区块 | 单元数 | 最大单元区块数 | 最大单元占三阶段 | 前 1 / 4 / 16 个区块 | 已加载区块 | 理论加速 | 最多缩短 |
|---|---:|---:|---:|---:|---|---:|---:|---:|
| spread-4 | 4 | 4 | 1 | 98.2% | 98.2% / 100.0% / 100.0% | 441 | 1.012× | 1.2% |
| spread-16 | 18 | 16 | 1 | 47.0% | 47.0% / 95.0% / 99.9% | 921 | 1.420× | 29.6% |
| spread-64 | 71 | 64 | 1 | 14.6% | 14.6% / 50.4% / 95.1% | 2745 | 1.702× | 41.3% |
| big-16 | 19 | 1 | 19 | 100.0% | 45.6% / 94.7% / 99.8% | 441 | 1.000× | 0.0% |
| big-64 | 81 | 1 | 81 | 100.0% | 13.5% / 51.2% / 95.9% | 569 | 1.000× | 0.0% |
| spread-16-players | 18 | 16 | 1 | 45.8% | 45.8% / 95.1% / 99.9% | 935 | 1.341× | 25.4% |
| normal-20-walk | 2 | 2 | 1 | 89.1% | 80.9% / 99.7% / 100.0% | 625 | 1.001× | 0.1% |
| normal-20-fly | 3 | 2 | 1 | 68.5% | 58.0% / 83.4% / 83.4% | 625 | 1.002× | 0.2% |
| normal-50-walk | 1 | 1 | 1 | 68.9% | 68.9% / 79.9% / 79.9% | 625 | 1.002× | 0.2% |
| normal-50-fly | 2 | 1 | 1 | 86.4% | 85.7% / 100.0% / 100.0% | 625 | 1.000× | 0.0% |

### 12.3 按区块的分布和单元

忙区块按设计稿 4.1 的定义粗算：本报告窗口内三个阶段累计耗时大于 0 的区块。
单元是把忙区块按切比雪夫距离 ≤ 2 连成的每个连通块（**只离线算，没有实现划分**）。
「前 1 / 4 / 16 个区块」是三阶段耗时按区块降序后的累计占比；
「最大单元占三阶段」是**最贵的那个单元**（按耗时，不按区块数）占三阶段总耗时的比例。

表中「理论加速」按 8 线程、完美并行、最大单元仍串行粗算：设一刻平均 `T`、
三阶段合计 `S`、最贵单元占 `u`，三阶段并行后的下界是
`max(S / 8, S × u)`，加速上限 `T / (T − S + max(S / 8, S × u))`。
它没有算划分、越界尾段、线程调度、缓冲圈、汇总发包的开销，所以是**乐观上界**。

几个读数：

- 分散 4 台机器时，一台 15×15 红石线阵列就占了三阶段的 98.2%，
  其它三台几乎不花时间；4 个单元、最大单元 98.2%，8 线程最多缩短 1.2%。
- 分散 64 台时忙区块 71 个、分出 64 个单元，最大单元降到 14.6%，
  但前 4 个区块仍占一半（50.4%），所以上界只有 **1.702×（缩短 41.3%）**。
- `big-16` / `big-64` 的全部忙区块连成 1 个单元（19 / 81 个区块），
  最大单元占 100%，理论加速 **1.000×**：一条连成一片的红石，分区一点忙也帮不上。
  这是设计稿第 8 节第 2 条已经写明的固有限制，本轮把它量出来了。
- 加 50 名假玩家之后（`spread-16-players`），三阶段占比从 56.1% 降到 46.8%，
  `inbox` 从 3.7% 升到 13.6%（收包、票表传播），上界从 1.420× 降到 1.341×。
- 真实地形四个场景没有机器，三阶段合计只有 **0.3–0.6%**，
  `random_ticks` 占 28.4–58.9%、`inbox` 占 31.2–59.8%；
  忙区块 1–3 个，理论加速 ≈ 1.00×。这些场景里该先做的是随机刻和收包，
  不是方块侧三个阶段。

### 12.4 结论（按设计稿第 7 节的判断标准）

1. **有机器时三阶段远超一刻的三分之一**（46.8–68.8%），`scheduled_ticks` 一项就占
   43.9–65.9%；`block_events` 几乎为 0（0.1%），`block_entities` 只有 0.3–2.9%。
   也就是说真正值得并行的是**计划刻**这一个阶段，方块事件和方块实体在这批机器里
   不是瓶颈。九台机器的输入是外部驱动的，绝大多数触发都落在计划刻里。
2. **没有机器时三阶段只有 0.3–0.6%**，远低于三分之一。按第 7 节的判断标准，
   普通世界（真实地形 + 20/50 人走飞）应该先去做占大头的随机刻（28–59%）、
   收包（31–60%）和 `light_updates`（机器场景里 8.5–32.6%，由同一批方块改动引出，
   却不在三个并行阶段里）。
3. **即便在最有利的 `spread-64`，8 线程的理论上限也只有 1.702×（一刻最多缩短
   41.3%）；16 台是 1.420×，4 台 1.012×，连成一片或真实地形是 1.000×。**
   上界还没扣掉划分开销、越界尾段、缓冲圈和 4.4 节「单元太小就不并行」的门槛
   （初值 50 µs）：本轮 71 个忙区块里前 16 个占 95.1%，多数单元单个触发只有几微秒，
   按门槛它们本来就会退回串行。实际收益必然低于上表。
4. **第 3 步（单元并行）的收益高度依赖负载形态**：只有「很多台互不相连、负载又大致
   均匀的重机器」才划算；一台大机器、普通世界、或玩家聚集但没有红石，都拿不到收益。
   建议先做设计稿第 2 步（忙区块索引和单元划分，只算不用），在真实场景里量出
   「过 50 µs 门槛的单元有几个」和越界次数，再决定第 3 步做不做。
   本轮数据**不支持**跳过第 2 步直接实现并行。

### 12.5 口径和已知限制

- 世界是超平坦（机器场景）或固定种子 `20261116` 的 normal 地形；没有生物、没有
  结构/地物之外的内容（世界生成队员正在做），机器由脚本搭而非玩家搭建。
- `light_updates` 是机器翻转红石块引出的光照重算，占 8.5–32.6%。它在 `Phase` 里
  排在计划刻之前，不在三个并行阶段内；如果单元并行真的落地，这一段仍然是串行的，
  所以 12.3 的上界还偏乐观。
- 机器的周期输入在 `inbox` 阶段执行，等价于管理员在世界线程上操作；它有几百微秒到
  几毫秒的开销，已经算进 `inbox`，没有偷偷塞进三阶段。
- 按区块统计只记「触发自己所在的区块」，不记触发读写到的邻居区块；设计稿 4.1 的
  忙区块定义还包括「有没到期的计划刻 / 醒着的方块实体」和「最近 100 刻内忙过」，
  本次离线统计用的是「这一窗口内真的触发过」，是**下界**（安静但排队中的区块没算）。
  它会让单元数偏多、最大单元偏小，因此 12.3 的加速上界仍然偏乐观。
- `normal` 场景只预生成了出生点周围 21×21 个区块；飞行玩家很快走出这片区域，
  `inbox` 里因此仍有票表传播和生成任务派发的开销（59.8% 的 `normal-50-fly`）。
  这一项不是随机刻，但没有从表里扣掉。
- 每个场景 3 轮、每轮多个 10 秒报告；分位数是多份报告按样本数加权的平均，
  再从 3 轮里取中位数，不能从直方图精确合并（同第 4 节的口径）。
- 测量时机器不空闲，见 12.1；**只用占比和同轮内的相对量作证据**。

（2026-11-16 按实现更新：`crates/mc-bamboo-game/src/profiler.rs`、
`crates/mc-bamboo-game/src/bench.rs`、`tools/mc-bamboo-loadtest/src/scenario.rs`、
`tools/mc-bamboo-loadtest/run-heavy.sh`、`summarize-heavy.py`；本文档第 12 节）

## 13. 多区域 tick 第 2 步：实际单元划分与越界（2026-11-16）

这一节回答 `docs/multi-region-tick-design.md` 第 7 节第 2 步的问题：真实划分能分出
几个单元、划分本身花多少、如果并行会越界多少次，以及按**实际划分**重算第 12 节
那个乐观上界之后还剩多少收益。第 3 步（真正并行）做不做，由这里的数字决定。

### 13.1 做了什么和怎么测

**代码。** `region/partition.rs` 维护忙区块（最近 `quiet_ticks = 100` 刻内排入过
计划刻 / 方块事件、有排队事件、有醒着方块实体，或最近 100 刻内满足过「醒着」的
区块），按切比雪夫距离 `≤ 2 × halo` 连成连通块，每块加缓冲圈是一个单元；
`halo = 1` 和 `2` 同时各维护一份。加入用局部 BFS 并联相邻单元，退出只把受影响
的那个连通块拆开重算；`naive_partition` 是全量朴素对照，只在测试和一个调试开关
`BAMBOO_PROFILE_PARTITION=2` 下每刻运行并断言两套划分逐刻相同。跨区块的方块实体
关注关系（第 1 步的 `watchers_cross_chunks`，这里细化成 `watcher_pairs`）是一条
额外的连接边；它可能让两个相距很远的单元范围相交，划分最后把这样的单元并起来，
保证「不同单元范围不重叠」的不变量。

越界统计在 `Level` 的每个带位置读写入口上观察一次实际碰到的区块
（`Observation::ChunkAccess`，共 65 个调用点，见 `mc-bamboo-blocks/src/world.rs`），
以 `TriggerBegin` / `TriggerEnd` 界定一次触发。两类越界分别统计：

1. 触发读或写了自己单元范围（忙区块加缓冲圈）以外的区块；
2. 触发位置不在任何单元的忙区块里（设计 4.3 的第 2 种，含延迟超过
   `quiet_ticks` 的单发刻）。

每刻记越界触发数、涉及的单元数、越界时碰到的最远距离（按区块算）；按「读 / 写」
和「触发方块的注册名」分组。报告还记全部访问数，用来证明观察点没有漏报。
三个阶段照常**串行**执行，划分结果只用来统计，不改变任何可观察行为。
开关是 `BAMBOO_PROFILE_PARTITION`，默认关：关着时 `World` 循环只判一次布尔值，
`World::new` 问一次 `Level`，之后每次读写只有一次布尔判断（连虚调用都没有）。
和红石缓存一样按第 0 步的口径，本轮**不同时开**缓存与划分统计；录制包装
（`Recording::observe`）会转发 `ChunkAccess`，所以两个开关同开也不会漏记。

**场景和复现。** 第 0 步的十个场景（`tools/mc-bamboo-loadtest/run-heavy.sh`：
spread-4 / 16 / 64、big-16 / 64、spread-16-players、normal-20/50 的 walk / fly），
每场景 3 轮、每轮 60 秒，开关打开（`PARTITION=1`）跑一遍、关闭（`PARTITION=0`）
再跑一遍；每 10 秒一份报告并清零，汇总脚本只统计「场景已搭好 + 人数达到目标」
的稳态报告，先在同一轮内按样本数加权算平均和占比，再取 3 轮中位数。

```bash
CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release -p mc-bamboo-loadtest
PORT=25994 PROFILE_SECS=10 ROUNDS=3 SKIP_BUILD=1 PARTITION=1 \
    tools/mc-bamboo-loadtest/run-heavy.sh /tmp/bamboo-partition-full
PORT=25994 PROFILE_SECS=10 ROUNDS=3 SKIP_BUILD=1 PARTITION=0 \
    tools/mc-bamboo-loadtest/run-heavy.sh /tmp/bamboo-partition-full
python3 tools/mc-bamboo-loadtest/summarize-partition.py /tmp/bamboo-partition-full
# 全量朴素对照（每刻断言增量 == 全量）
PORT=25997 PARTITION=2 ROUNDS=1 DURATION=10 \
    tools/mc-bamboo-loadtest/run-heavy.sh /tmp/bamboo-partition-verify spread-16
```

**测量时机器不空闲**：这台机器上同时有别的代码任务在编译，10 场景 × 3 轮 ×
开关两遍共约 73 分钟。绝对毫秒数噪声很大（同一场景跨轮 p50 可以差 3 倍），
**占比、单元个数、越界比例和同轮内的相对量才是主证据**。剖析器的分位数落在
对数直方图桶下界，是偏保守的估计（第 2 节）。

### 13.2 划分阶段每刻的耗时

| 场景 | 划分 p50 / p95 (ns) | 占一刻 | 三阶段占一刻 | 打开时 tick p50 / p95 (ms) |
|---|---:|---:|---:|---:|
| spread-4 | 4096 / 4865 | 0.133% | 76.3% | 0.655 / 20.972 |
| spread-16 | 4711 / 7269 | 0.104% | 77.6% | 1.180 / 33.135 |
| spread-64 | 10744 / 27307 | 0.070% | 74.0% | 10.486 / 81.090 |
| big-16 | 6656 / 11606 | 0.132% | 77.0% | 1.311 / 35.652 |
| big-64 | 9419 / 245760 | 0.395% | 86.0% | 3.827 / 67.109 |
| spread-16-players | 5120 / 20890 | 0.103% | 63.9% | 2.884 / 41.943 |
| normal-20-walk | 3520 / 4096 | 0.202% | 0.4% | 1.835 / 2.130 |
| normal-20-fly | 2560 / 8192 | 0.175% | 0.6% | 0.918 / 2.621 |
| normal-50-walk | 2560 / 3584 | 0.104% | 0.3% | 2.621 / 4.089 |
| normal-50-fly | 1152 / 2611 | 0.096% | 0.2% | 1.285 / 1.521 |

划分本身都在 **1–11 µs / 刻（p50）**，占一刻 **0.07%–0.40%**；`big-64` 的 p95
到 246 µs 是 81 个忙区块同时变化时的一次局部重算，和整机负载叠加出来的尖峰。
`BAMBOO_PROFILE_PARTITION=2` 打开全量朴素对照后，额外耗时 0.6–6.5 µs / 刻，
且 200 刻随机增删活动的单元测试逐刻断言增量划分和全量划分相同。

开关打开时方块逻辑的读写都多一次 `Observation::ChunkAccess` 虚调用和直方图记账，
**`scheduled_ticks` 阶段在 `spread-16` 上从约 1.29 ms 涨到约 3.48 ms（2.7 倍）**；
同轮 A-B-A 交替（`compare-partition-overhead.sh`，A = 开关开、B = 关）里，红的
一侧 p50 是关的一侧的 0.82–0.94 倍（关更快）。这个开关只给测量用，正式服务端
永远是关的；**不能据此判断关着时的性能**，关着时对 main 的对比见 13.6。

### 13.3 单元个数、大小、稳定性

| 场景 | 单元数 | 忙区块 | 平均大小 | 大小分布 | 合并 / 拆分（每秒） |
|---|---:|---:|---:|---|---:|
| spread-4 | 4.0 | 4.0 | 1.00 | 全是 1 区块 | 0.00 / 0.00 |
| spread-16 | 15.6 | 17.6 | 1.13 | 1 区块为主，少量 2 区块 | 0.00 / 0.10 |
| spread-64 | 61.1 | 68.1 | 1.11 | 1 区块为主，少量 2 区块 | 0.00 / 0.70 |
| big-16 | 1.0 | 18.6 | 18.59 | 一个 18–19 区块的大单元 | 0.00 / 0.10 |
| big-64 | 1.0 | 76.5 | 76.52 | 一个 71–81 区块的大单元 | 0.00 / 5.31 |
| spread-16-players | 15.6 | 17.6 | 1.13 | 同 spread-16 | 0.00 / 0.10 |
| normal-20-walk | 1.3 | 1.4 | 1.02 | 1 区块 | 0.00 / 0.17 |
| normal-20-fly | 2.0 | 2.3 | 1.14 | 1 区块为主 | 0.00 / 0.28 |
| normal-50-walk | 0.4 | 0.4 | 1.00 | 1 区块 | 0.00 / 0.10 |
| normal-50-fly | 1.2 | 1.5 | 1.00 | 1 区块 | 0.00 / 0.22 |

- 和第 12 节离线粗算的 4 / 16 / 64 个单元基本一致；这回是**按第 1 步的活动索引
  和 100 刻迟滞实际算出来的**，忙区块因此略多（spread-64 是 68 而非 71，
  单元 61 而非 64：少数相距 ≤ 2 个区块的机器被连成了一个单元）。
- 单元极其稳定：机器布局固定，几乎不合并；`big-64` 的拆分 5.31 次/秒来自
  个别机器在两个忙区块之间短暂落回安静、100 刻迟滞没兜住的边界情形，
  不是持续的抖动。
- 加 50 名假玩家不改变划分：设计 4.5 的「实体不参与单元划分」成立。
- 连成一片的 `big-*` 仍然只有 1 个单元，这是第 8 节风险 2 的固有限制。

### 13.4 越界：halo = 1 和 2 的对比

| 场景 | 每刻越界触发占比（halo 1 / 2） | 第 1 种（读 / 写越界） | 第 2 种（未归属） | 最远距离 | 越界主要方块 |
|---|---:|---:|---:|---:|---|
| spread-4 | 0.00% / 0.00% | 0 / 0 | 0 | 0 区块 | — |
| spread-16 | 0.17% / 0.17% | 0 / 0 | 6 | 0 区块 | 计划刻（未归属） |
| spread-64 | 0.40% / 0.40% | 0 / 0 | 54 | 0 区块 | 计划刻（未归属） |
| big-16 | 0.30% / 0.30% | 0 / 0 | 10 | 0 区块 | 计划刻（未归属） |
| big-64 | 0.36% / 0.36% | 0 / 0 | 49 | 0 区块 | 计划刻（未归属） |
| spread-16-players | 0.25% / 0.25% | 0 / 0 | 9 | 0 区块 | 计划刻（未归属） |
| normal-* | 0.00% / 0.00% | 0 / 0 | 0 | 0 区块 | — |

**读数解释，和「漏记」区分开**：`spread-16` 的短窗口里统计到 356 万次读、
1.9 万次写，全部落在各自单元范围内；越界统计的观察点是真的在报，不是开关没接上。
这批机器由脚本每 12 刻翻红石块、往源头箱补物品，所有触发都落在刚排过刻的
忙区块里；越界的 6 / 54 / 10 / 49 次是**第 2 种**：延迟超过 `quiet_ticks` 的
单发计划刻到期时，所在区块已经退出忙集合，按设计 4.2 走串行尾段，
下一刻重新标忙。它们占总触发的 0.17%–0.40%，尾段占三阶段耗时 < 0.01%。

**halo = 1 和 2 在这批场景里完全一样**：没有一次第 1 种越界，最远距离都是 0，
说明 1 圈缓冲（16 格）已经覆盖了九台机器一次触发的全部读写（活塞 12 格、
动力铁轨 8 格、默认红石线的单格更新都在范围内；15 格拉满的红石线连锁和
实验求值器没出现在这批机器里）。构造好的单元测试
`a_write_outside_the_halo_is_reported_as_an_out_of_unit_trigger` 用活塞从忙区块
推进缓冲圈外，验证 halo 1 的最远距离 2 区块、halo 2 是 1 区块，两套都能报出来；
故意漏记「写」这一种访问时，同一个场景会报出越界数掉到 0
（`a_missing_write_access_is_detected_by_the_piston_scenario`）。

换句话说：**在这些负载里 `halo` 用 1 就够了，2 圈白白多占区块**。但第 10 节
核对过的实验红石求值器一次能扩散 15 格线网再加 1 格邻居，从忙区块最边上出发
仍可能碰到 1 圈之外；`halo` 保持配置项，等有真实红石线大阵列时再量。

### 13.5 用实际划分重算第 0 步的上界

第 12 节用「本窗口内真的触发过」的区块离线粗算，把越界、划分、缓冲圈和
「单元太小就不并行」的门槛都当 0，得到 1.0–1.7 倍的乐观上界。这里用实际
划分（每个单元的三阶段累计耗时）、越界尾段（越界 / 未归属触发的耗时进串行）
重算 8 线程上界；`halo = 1 / 2` 结果相同，因为没有第 1 种越界。

| 场景 | 第 12 节离线估计 | 本次实际划分（halo 1 = 2） | 差在哪 |
|---|---:|---:|---|
| spread-4 | 1.012× | 1.011× | 一致 |
| spread-16 | 1.420× | 1.683× | 本轮三阶段占比更高（77.6% 对 56.1%） |
| spread-64 | 1.702× | 2.590× | 同上（74.0% 对 48.9%）；本轮噪声更大 |
| big-16 | 1.000× | 1.003× | 一致，1 个单元 |
| big-64 | 1.000× | 1.002× | 一致，1 个单元 |
| spread-16-players | 1.341× | 1.491× | 本轮三阶段占比 63.9% 对 46.8% |
| normal-20-walk | 1.001× | 1.004× | 一致（噪声） |
| normal-20-fly | 1.002× | 1.003× | 一致 |
| normal-50-walk | 1.002× | 1.002× | 一致 |
| normal-50-fly | 1.000× | 1.002× | 一致 |

**这张表不能被读成「第 3 步能加速 2.6 倍」**：两轮测量的绝对毫秒数差别很大
（同一 `spread-64` 第 12 节 tick 平均 15.4 ms，本轮开关打开时 p50 就 10.5 ms、
p95 81 ms），三阶段占比随之从 48.9% 涨到 74.0%；上界对这一段特别敏感。
**能用的结论是结构性的**：连成一片和真实地形仍是 ≈ 1.00×；只有分散的、
负载又大致均匀的重机器能分出几十个单元；越界尾段在这批场景里 < 0.01%，
不构成瓶颈。按第 12 节已经指出的另两项再扣：`light_updates` 占 8–33%
且不在并行范围；设计 4.4 的 50 µs 门槛下，spread-64 的 61 个单元里前 16 个
占了三阶段耗时的 95%，多数单元单个触发只有几微秒，本来就会退回串行。

### 13.6 开关关闭时对 main 的性能

严格 A-B-A 交替（`compare-partition-micro.sh`，A = 第 1 步结束时的
`a134487a` 独立工作树，B = 本分支且开关关闭；5 轮，每轮取两份 A 的中位数，
逐对比值再取中位数）：

| 基准 | 逐对比值中位数 | 硬指标 |
|---|---:|---|
| 九台机器 `cache_bench 4000 1`（关缓存那侧） | **1.003** | ≤3% ✅ |
| 三种计划刻形状 `ticks_bench`（16 / 1024 / 4096 区块，batch + rolling） | **1.000** | ≤3% ✅ |

九台机器逐项：0.974–1.015；三种形状的六个数字：0.987–1.005。
`compare-partition-overhead.sh` 的 `spread-16` 压测（3 对，每对 A-B-A）逐对
p50 比值 1.125 / 1.823 / 1.091、p95 比值 0.929 / 1.436 / 0.957，波动来自同时
跑着的其他子代理（第 1 步 16.5 节记录过同样的现象，当时 6 对里有 2 对直接被
系统 Killed）。**这一项数据不足以判定 3%**，正式判定以两个微基准为准。

开关打开时（同轮 A-B-A 交替，A = 开、B = 关）`spread-16` 的
`scheduled_ticks` 阶段从约 1.29 ms 涨到约 3.48 ms，整刻 p50 从约 0.94 ms
涨到约 1.10 ms（约 +17%，且 p95 因噪声反而更低）。**打开开关明显变慢**，
它只是测量工具，正式服务端不开。

### 13.7 结论：第 3 步做不做、`halo` 用几

1. **`halo` 用 1。** 十个场景里第 1 种越界一次都没有，`halo=2` 和 `halo=1`
   的越界次数、尾段耗时、理论上限逐位相同；2 圈只会让每个单元的缓冲区块从
   9 个变 25 个，把分散机器更快连成一片。保持它可配置，留给出真实红石线
   大阵列（实验求值器）时再测。
2. **越界不是问题。** 第 2 种越界（迟到的单发计划刻）占触发的 0.17–0.40%，
   尾段占三阶段 < 0.01%；设计 4.3 的「原地等到尾段」足够兜住。
3. **划分阶段本身也不是问题**：p50 1–11 µs，占一刻 ≤ 0.40%，关着时零开销。
4. **第 3 步只在「很多台互不相连、负载大致均匀的重机器」里值得做**，而且
   预计实际加速远低于上界。`spread-64` 是最有利的场景：61 个单元，但按
   50 µs 门槛多数单元会退回串行，`light_updates` 还占着 8–33% 的串行段；
   第 12 节实测的 1.702× 上界和本轮 2.590× 都只是「完美并行 + 不扣门槛」的
   乐观值，实际收益估计在 1.1–1.3× 量级，且只对这一类人造场景成立。
5. **普通世界（真实地形 + 20/50 人）和连成一片的机器都拿不到收益**
   （≈ 1.00×）。按第 7 节的判断标准，应该先去做随机刻、`light_updates`
   和收包，而不是按表往下实现单元并行。**本轮数据不支持现在做第 3 步。**

### 13.8 独立复核与一次瞬时探针失败

`docs/multi-region-tick-design.md` 第 10 节的三项原版数值在本步按 26.3 字节码
核对：默认红石求值器单格 ±2 格、连锁最多 15 格，实验求值器一次可达 15 格
线网再加 1 格邻居；动力铁轨沿轨道两个方向各 8 格（`depth >= 8` 提前返回）
再加 1 格邻居查询；`ServerLevel.tick` 给 `blockTicks` 和 `fluidTicks` **各**
65536 的独立配额，`LevelTicks.canScheduleMoreTicks` 到上限是「留到下一刻」
而不是丢弃，由全世界一条 `toRunThisTick` 队列计数。结论写进了设计稿
4.3 的表、4.7 末段和第 10 节，没有抄反编译源码。

联机探针跑过多轮：官方 hy4 探针全部 719/719；`tools/probe.sh --loaded`
两遍全过（各 2 × 719/719）多轮复现。其中有一次 `--loaded` 的第二遍出现
`PROBE RESULT 717/719`，两条失败都是 `placement: the log and the torch arrive
in one section update ...` / `the breaker gets the same section update`；紧接着
的三次重跑（含同一端口前后各一次）都是 2 × 719/719，第 1 步基线工作树的
`--loaded` 也是 2 × 719/719。这两条是官方探针里和区块交付时序有关的检查，
本次改动不碰交付路径（默认开关关闭时只有 `clear_activity_touched` 两个
`Vec::clear`），判为第 0 步报告里已经写明的整机负载 / 时序噪声，不是回归；
报告里如实保留。

### 13.9 口径和限制

- 只统计三个方块侧阶段里的触发；玩家放 / 破坏方块、实体落地在串行阶段执行，
  按设计 4.2 不进划分，也不进越界统计。
- 观察点覆盖 `World` 里 65 个带位置的 `Level` 调用点；短窗口里 `spread-16`
  统计到 356 万次读 / 1.9 万次写，全部在范围内。没有覆盖的读写只会让越界数
  偏小，构造好的改坏确认测试用来防住「漏记一种访问」这类实现错误。
- 划分统计和红石缓存按第 0 步的口径不同时打开；`Recording::observe` 会
  转发 `ChunkAccess`，两个开关同开也不会漏记，但没有在这批测量里用。
- 第 2 种越界只报「触发不在忙区块里」，不按方块类型分组（报告里
  `out-block` 一行为空）；延迟超过 `quiet_ticks` 的单发刻是这一类的全部来源。
- 单元耗时按「单元里坐标最小的忙区块」做稳定编号累计；划分拓扑变化时
  旧编号的耗时不会串到新单元。理论上限按 8 线程、完美并行、最贵单元串行
  粗算，没扣线程调度、汇总发包和 4.4 门槛，仍是乐观上界。
- 两遍测量共 73 分钟，机器上同时有别的代码任务；**只用占比、单元数、
  越界比例和同轮内的相对量作证据**，跨轮 / 跨章节的绝对 ms 不能直接相减。

## 14. 岛的基线：玩家分成 K 组、相距很远（2026-11-16）

这一节是 `docs/island-implementation-plan.md` 每一步的对照基线：玩家分散在几处、
各处都有机器和掉落物时，**现在**（一条世界线程、一个 `Region`）每刻花多少、花在哪，
以及「如果 K 组各自独立跑」理论上最多能快多少。

### 14.1 场景和怎么测

`tools/mc-bamboo-loadtest/src/scenario.rs` 新增 `islands-1` / `islands-2` / `islands-4` /
`islands-8`：

| 项 | 值 |
|---|---|
| 组数 K | 1 / 2 / 4 / 8，组原点沿 x 轴每隔 64 个区块（1024 格）一个 |
| 每组的假玩家 | 10 名，`wander`（出生点附近 8 格内游走），视距 8 |
| 每组的机器 | 第 12 节的九台机器各一台，3×3 摆、间距 48 格；周期输入的相位每组相同 |
| 每组的掉落物 | 256 个，16×16、间距 2 格（不会合并），离玩家约 70 格（捡不到） |
| 强制加载 | 每组各自一个 13×13 区块的矩形（`/forceload` 票），组和组之间不加载 |
| 世界 | 超平坦，不存盘 |

假玩家照常在出生点进服，服务端的压测钩子按名字编号把第 `i` 名用控制台 `/tp` 送到
第 `i % K` 组（`BenchWorld::console_command`），之后假玩家在那里游走。
**（2026-11-18 更正）控制台的 `/tp <玩家> <坐标>` 报 `permissions.requires.player`，假玩家其实
全部留在第 0 组，只有机器和掉落物分在各组；本节的数字是这样量的。见 16.1。**每组内容逐位相同，
所以 `islands-1` 就是「一组单独跑」的对照。

**为什么 64 个区块**：按总设计稿 6.1，视距 10 时两名玩家的区块坐标差到 36 一定不合并；
一组自己（强制加载的矩形加玩家视野）横向约 21 个区块，64 让组和组的已加载区块之间
空出 40 多个区块，视距到 16 也仍然是不同的岛。单元测试
`island_groups_are_far_apart_and_cover_their_content` 钉住「不同组的强制加载区块
切比雪夫距离 > 36」。

**复现**（`INTERLEAVE=1` 是这次给 `run-heavy.sh` 加的：轮在外、场景在内，同一轮的
四个场景挨着跑，机器忙闲对它们的影响接近）：

```bash
CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release -p mc-bamboo-loadtest
PORT=25981 ROUNDS=5 SKIP_BUILD=1 PARTITION=0 INTERLEAVE=1 \
    tools/mc-bamboo-loadtest/run-heavy.sh /tmp/bamboo-islands islands-1 islands-2 islands-4 islands-8
python3 tools/mc-bamboo-loadtest/summarize-islands.py /tmp/bamboo-islands/off
```

本次实际是每次一轮、连跑 5 次再把 `round-1` 改名合并（单次命令要在 10 分钟内结束），
顺序同样是轮在外、场景在内。稳态筛选和第 12 节相同（场景搭好、人数到目标 90%、
已加载区块到本轮峰值、丢掉 ready 后第一份报告），每轮 60 秒、每 10 秒一份报告，
先在轮内按样本数加权，再取 5 轮中位数。`PARTITION=0`，划分统计关闭；
`BAMBOO_PROFILE_CHUNKS=1` 照第 12 节打开（用它把三阶段耗时按区块分到各组）。

**测量时机器不空闲**：同时有别的子代理在编译和测量，1 分钟平均负载在 4.8–19.7 之间
起伏。`islands-1` 五轮的 tick 平均是 2.19 / 3.05 / 2.19 / 2.94 / 4.26 ms，同一场景跨轮
差到 2 倍；**能用的是同一轮里各场景之间的比值和各阶段的占比**。

### 14.2 结果（5 轮中位数）

| 场景 | tick p50 / p95 / p99 (ms) | tick 平均 (ms) | 每组平均 (ms) | 已加载区块 | 主控串行段 S (ms) | K 组独立跑的上限 |
|---|---|---:|---:|---:|---:|---:|
| islands-1 | 1.784 / 7.654 / 16.996 | 2.942 | 2.942 | 483 | 0.019 | 1.00× |
| islands-2 | 2.726 / 12.160 / 28.525 | 4.916 | 2.458 | 772 | 0.022 | 2.00× |
| islands-4 | 6.607 / 25.166 / 56.209 | 10.177 | 2.544 | 1350 | 0.032 | 3.44× |
| islands-8 | 16.777 / 57.880 / 120.795 | 24.986 | 3.123 | 2506 | 0.042 | 8.18× |

各阶段平均（ms，括号是占一刻）：

| 场景 | inbox | light_updates | scheduled_ticks | random_ticks | entities | block_entities | entity_sync_and_tracking | chunk_sending | 其余合计 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| islands-1 | 0.199 (6.8%) | 0.421 (14.3%) | 0.901 (30.6%) | 0.267 (9.1%) | 0.898 (30.5%) | 0.052 (1.8%) | 0.117 (4.0%) | 0.046 (1.6%) | 0.04 |
| islands-2 | 0.252 (5.1%) | 0.630 (12.8%) | 1.539 (31.3%) | 0.332 (6.8%) | 1.755 (35.7%) | 0.076 (1.5%) | 0.210 (4.3%) | 0.070 (1.4%) | 0.06 |
| islands-4 | 0.468 (4.6%) | 1.138 (11.2%) | 3.059 (30.1%) | 0.519 (5.1%) | 4.342 (42.7%) | 0.130 (1.3%) | 0.457 (4.5%) | 0.122 (1.2%) | 0.08 |
| islands-8 | 0.824 (3.3%) | 2.221 (8.9%) | 6.147 (24.6%) | 0.879 (3.5%) | 12.929 (51.7%) | 0.237 (0.9%) | 1.307 (5.2%) | 0.232 (0.9%) | 0.16 |

**口径。**

- **主控串行段 S** = `delivery` + `weather_and_time` + `tick_tail` + 子项 `ticket_update`
  （票表和等级传播；后者一部分在 `inbox` 里），也就是以后留在主控上、不随岛并行的那部分。
  它在这四个场景里只有 0.02–0.04 ms，占一刻 < 1%。`inbox` 里剩下的是收包和压测钩子，
  以后跟着玩家进各自的岛。
- **K 组独立跑的上限** = 同一轮里 `T_K / (S_K + (T_1 − S_1))`，再取 5 轮中位数：
  K 个岛在 ≥ K 条线程上完美并行时，每刻约是「主控串行段」加「一个岛单独跑一刻」。
  没扣线程调度、跨岛消息、合并拆分、主控和岛之间交接的开销，是**乐观上界**。
  本机 10 个性能核，K = 8 时线程数不是瓶颈。
- 各组三阶段耗时（按 `chunk-phases` 的区块 x 坐标分组）最大 / 平均是 1.00–1.06，
  组和组的方块侧负载是均衡的。

### 14.3 读数

1. **玩家分散时，岛的收益是线性的，主控不是瓶颈。** 每组平均耗时在 2.5–3.1 ms 之间，
   K 组的总耗时近似 K 倍；以后留在主控上的串行段 0.02–0.04 ms，按 Amdahl 定律
   K = 8 的上限仍是约 8 倍。这和第 12、13 节的单元并行（普通世界约 1.00 倍）是
   两种负载形态：单元帮的是「一个地方很多机器」，岛帮的是「玩家分散」。
2. **基线里 `islands-8` 的上限 8.18× 略超过 8，原因是实体阶段在一个大 `Region` 里超线性
   （已查清并修掉，见 `docs/performance-optimizations.md` 第 19 节）。**
   改之前掉落物每个每刻的 `entities` 耗时：`islands-1` 3.5 µs、`islands-2` 3.4 µs、
   `islands-4` 4.2 µs、`islands-8` 6.3 µs。不是漏斗关注表、吸取盒扫描或
   `EntityStore.grid` / `index` / `taken` 的缓存问题，而是
   `crates/mc-bamboo-game/src/drops.rs` 的 `pickup_for`：**每名玩家每刻都把整张
   `EntityStore` 遍历、克隆成 `Entity`，再按盒子过滤**。每组的玩家数和掉落物数都随 K
   线性增长，于是这一段的单价 ∝ K、总量 ∝ K²，互不相邻的组互相拖慢。分段计时和
   `sample` 把增长全归到这一段：微基准里实体 tick 每个物品的耗时在 N = 1→16 时
   稳定在 2.24–2.29 µs，捡起那一段却从 0.52 µs 涨到 8.30 µs（每次翻倍都正好翻倍）。
   修法是拿已有的空间索引 `EntityStore::for_each_in(reach)` 代替全表扫描；它内部已按
   `intersects` 精确过滤并按 uid 升序访问，候选名单和落地顺序逐项不变，所以行为逐位一致。

   **修后数字**（同一台机器、`INTERLEAVE=1` 同轮交替 3 轮中位数，`DURATION=35`、
   `PROFILE_SECS=10`、`PARTITION=0`；复现命令和逐轮数字见性能优化记录第 19 节）：

   | 场景 | 改前 `entities` (ms) | 改后 `entities` (ms) | 改前 µs/物品 | 改后 µs/物品 | 改前 K 组独立跑上限 | 改后 |
   |---|---:|---:|---:|---:|---:|---:|
   | islands-1 | 0.815 | 0.738 | 3.18 | 2.89 | 1.00× | 1.00× |
   | islands-2 | 1.526 | 1.021 | 2.98 | 1.99 | 1.63× | 1.42× |
   | islands-4 | 4.699 | 2.614 | 4.59 | 2.55 | 3.58× | 3.80× |
   | islands-8 | 12.891 | 4.364 | 6.29 | 2.13 | 8.78× | 6.09× |

   「改前」这一列是本次同轮复现（和第 14.2 节 2026-11-16 的 5 轮基线 3.5 / 3.4 /
   4.2 / 6.3 µs 同口径，比值一致），不是把两轮不同时间的数字混在一起比。
   修后单价 1.99–2.89 µs 不再随 K 增长（逐轮 K=8/K=1 的比值 0.74 / 0.66 / 1.06，
   都落在噪声里；改前是 1.93 / 2.55 / 1.55）。`islands-8` 的 `entities` 阶段降了
   66%，整刻 mean 24.421 → 16.688 ms；拆成 K 个岛的乐观上限也从 8.78× 回落到
   6.09×（低于 K，符合「超线性已经去掉」的预期）。剩下的 K=8 上限低于 8 主要来自
   别处的尖峰叠加和噪声，见下面第 4 条。
3. **其余阶段大体线性。** 每组的 `scheduled_ticks` 0.77–0.90 ms、`light_updates`
   0.28–0.42 ms、`random_ticks` 0.11–0.27 ms；`entity_sync_and_tracking` 在 K = 8 时
   每组 0.16 ms（K = 1–4 时 0.10–0.12），玩家多了配对表稍贵。
4. **p95 / p99 随 K 增长得比平均快**（p99 17 → 121 ms）：每组周期输入的相位相同，
   八组的红石线阵列在同一刻一起全片重算，单线程时尖峰叠加；分成岛之后各岛各自
   承担自己的尖峰。这一项是场景「每组逐位相同」的副作用，也正好是最坏情况。
5. 已加载区块 483 / 772 / 1350 / 2506：每多一组正好多 289 个，组和组的已加载区域
   互不相连；第 0 组多出来的是出生点附近的区块。

### 14.4 口径和限制

- 超平坦，没有生物；掉落物是唯一的实体。真实地形下的随机刻份额（第 12 节 28–59%）
  这里只有 4–9%，以后要再加一个真实地形的分组场景（要先按每组的地表高度送人）。
- 假玩家进服时都在第 0 组，`/tp` 之后才去自己那一组；稳态筛选按「已加载区块到峰值」
  丢掉了这段过渡。
- 「独立跑」的上限用的是同一轮的 `islands-1`；`islands-1` 本身跨轮差到 2 倍，
  所以单轮比值在 5.6–12.3（K = 8）之间，中位数 8.18。
- 剖析器的分位数落在对数直方图桶下界（第 2 节），是偏保守的估计。

（2026-11-16 按实现更新：`tools/mc-bamboo-loadtest/src/scenario.rs` 的 `Islands*`、
`crates/mc-bamboo-game/src/bench.rs` 的 `spawn_item` / `player_names` / `console_command`、
`tools/mc-bamboo-loadtest/run-heavy.sh` 的 `INTERLEAVE`、`summarize-islands.py`）

（2026-11-16 第 0 步：14.3 第 2 条补上 `pickup_for` 全表扫描这个原因和修后同轮数字；
修复只改 `drops.rs::pickup_for` 的候选收集，14.2 的 5 轮基线保留作历史对照）

## 15. 岛的实施计划第 8 步：分区器（只算不用，2026-11-17）

这一节只回答「按 6.1 的规则，现有压测场景能分出几个岛、合并 / 拆分多不多、
分区器自己每刻花多少」。第 8 步**不改运行时行为**：`Region`、Director 的交付
路径、`Owner::Region(id)`（恒为 0）全都照旧；分区器在主控侧按「票想要加载的
区块」（加载等级 ≤ 33）并上还没收回的区块维护 4×4 区块的 section 计数、
≤ 2 的合并和 ≥ 4 持续 200 刻的拆分。`BAMBOO_PROFILE_ISLANDS` 默认关，
`1` 打开统计，`2` 再打开每刻全量对照；关着时正式路径只有一次布尔判断。

### 15.1 怎么测

`run-heavy.sh` 加了 `ISLANDS`（默认 0），把开关透给服务端进程。7 个场景
按 `INTERLEAVE=1` 同一轮挨着跑，每场景一个全新进程、`DURATION=20`、
`PROFILE_SECS=5`，超平坦和真实地形各按场景自己的配置，`PARTITION=0`
（单元划分统计关闭，不和本次的数字混在一起）：

```bash
CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release -p mc-bamboo-loadtest
PORT=26596 DURATION=20 PROFILE_SECS=5 ROUNDS=1 SKIP_BUILD=1 PARTITION=0 \
    INTERLEAVE=1 ISLANDS=1 tools/mc-bamboo-loadtest/run-heavy.sh \
    /tmp/bamboo-island-step8/report \
    islands-1 islands-2 islands-4 islands-8 spread-16 normal-20-walk normal-20-fly
# 全量对照：2 会让分区器每刻断言增量 == 全量，并在 pump 收敛后对账等级 / owner
ISLANDS=2 DURATION=8 PROFILE_SECS=4 PORT=26594 SKIP_BUILD=1 PARTITION=0 \
    tools/mc-bamboo-loadtest/run-heavy.sh /tmp/bamboo-island-step8/verify \
    islands-2 normal-20-fly
```

报告里的 `island_partition (step 8, ...)` 段由 `island_partition_stats.rs` 生成：
`island_partition_ns` 是分区器 `tick` 自己（含常开的局部不变量检查），
`bookkeeping_ns` 是 `pump` 里把等级变化 / owner 事件折算成增量的耗时，
`verify_ns` 只在 `=2` 打开（每刻全量重算 + 全量对账）。`island-size-sections`
和 `island-size-chunks` 是两种大小分布（每岛非空 section 数、每岛依据区块数，
同一格在两套集合里只记一次）。合并 / 拆分给窗口内总数、每刻和每秒（20 TPS）。
数字按报告窗口的样本刻数加权，丢掉搭场景那一份报告；单轮、机器上有别的任务
在编译和测量，绝对耗时只作参考。

### 15.2 岛数、大小和合并 / 拆分频率

| 场景 | 岛数 mean / 中位数 / 最大 | 每岛 section（分布） | 每岛依据区块（分布） | 合并 / 秒 | 拆分 / 秒 | 待拆分登记 / 刻 | 登记后被取消 |
|---|---|---|---|---:|---:|---:|---:|
| islands-1 | 1.00 / 1 / 1 | 36 | 483 | 0 | 0 | 0 | 0 |
| islands-2 | 2.00 / 2 / 2 | 25 ×100 刻、36 ×100 刻 | 289、483 | 0 | 0 | 0 | 0 |
| islands-4 | 4.00 / 4 / 4 | 25 ×300 刻、36 ×100 刻 | 289、483 | 0 | 0 | 0 | 0 |
| islands-8 | 8.00 / 8 / 8 | 25 ×707 刻、36 ×101 刻 | 289、483 | 0 | 0 | 0 | 0 |
| spread-16 | 1.00 / 1 / 1 | 69 | 921 | 0 | 0 | 0 | 0 |
| normal-20-walk | 1.00 / 1 / 1 | 49 | 625 | 0 | 0 | 0 | 0 |
| normal-20-fly | 1.00 / 1 / 1 | 49 | 625 | 0 | 0 | 0 | 0 |

- `islands-K` 从头到尾就是 K 个岛：每组之间隔 64 个区块（第 14 节），
  按 4×4 网格换算成 16 个 section，远大于合并距离 2；每组的 25 个非空
  section 是 13×13 的强制加载矩形加玩家视野，出生点那一组多出视距覆盖的
  11 个 section。组数正好验证了「相距很远的玩家各成一个岛」。
- **稳态窗口内合并 / 拆分都是 0 次**：这些场景的票布局从搭好之后就不变，
  没有两岛靠近到 ≤ 2 个 section，也没有哪个岛断成相距 ≥ 4 个 section 的两块。
  拆分迟滞（200 刻）因此没有机会到点。随机移动 / 随机挂票的模糊测试
  （`island_partition.rs` 里 5 个种子 × 400 刻，及 `=2` 的正式 `World::tick`）
  才覆盖合并、拆分、登记取消这几条路径；「真实玩家轨迹下的迟滞参数合不合适」
  仍是第 11 步要量的东西，本节的数字不能代替。
- 不变量失败全为 0：不同岛的非空 section 距离 > 2（也就是票想加载的
  区块不相邻）、每个非空 section 恰好在一个岛、每个依据区块恰好在一个岛。
  `=2` 的 `islands-2` / `normal-20-fly` 冒烟跑完没有一次全量对照报错。

### 15.3 分区器每刻的耗时（纳秒）

按样本刻数加权的稳态报告（`island_partition_ns` / `bookkeeping_ns`；
分位数落在对数直方图桶下界，偏保守）：

| 场景 | 分区器 mean / p50 / p95 (ns) | pump 记账 mean (ns) | 全量对照 mean (`=2`, ns) | 合计 mean (µs) |
|---|---:|---:|---:|---:|
| islands-1 | 6607 / 501 / 50526 | 2831 | — | 9.4 |
| islands-2 | 5108 / 459 / 30476 | 2027 | 239473（`=2` 冒烟） | 7.1 |
| islands-4 | 9477 / 491 / 50513 | 3478 | — | 13.0 |
| islands-8 | 15389 / 448 / 53235 | 5849 | — | 21.2 |
| spread-16 | 254 / 192 / 576 | 36 | — | 0.29 |
| normal-20-walk | 1215 / 1052 / 1811 | 309 | — | 1.52 |
| normal-20-fly | 1226 / 1088 / 1820 | 322 | 194362（`=2` 冒烟） | 1.55 |

p50 都在 0.2–1.1 µs（变化很少的刻只处理几条增量）；p95 在 `islands-K`
里到 30–53 µs，来自假玩家同时跨区块时一次上百条等级变化 / owner 事件，
以及每 20 刻对最近变空的岛做一次连通性检查。最大的单刻 0.1–0.16 ms，
远小于 50 ms 的整刻预算。`=2` 的全量对照约 0.19–0.24 ms/刻，是**调试
模式专用**，不在正式路径上。开关默认关，缺省配置下 `World::tick` 一分钱不付。

同轮 A-B-A（同一份二进制，`ISLANDS=0` 对 `ISLANDS=1`，`DURATION=12`、
`PROFILE_SECS=4`，3 轮）的 `tick_total` 比值：`islands-1` 逐轮 mean
0.814 / 0.851 / 1.268（中位数 0.851），`normal-20-walk` 1.005 / 1.313 /
0.789（中位数 1.005）。单轮波动和同机背景编译噪声同量级，两个场景都在
噪声内；第 6.1 节要求的正式 3 轮 A-B-A 留到合并时由审阅人复跑。

### 15.4 口径和限制

- 只有一轮、每场景 20 秒，不是长时间的玩家轨迹；合并 / 拆分的 0 次只说明
  稳态布局不动，不说明迟滞参数（4×4 网格、2 / 4 / 200 刻）已经在真实轨迹上
  验证过（第 11 步）。
- 报告窗口内 `desired` 的均值比 `held` 略小（`islands-1` 447 对 483），
  因为票想要加载的区块是等级 ≤ 33 的集合，已交付但仍在 100 刻逗留期的
  区块靠 owner 补进来；两套集合取并集，同一格只记一次。
- 分区器耗时的 `Instant` 取钟本身也在计时里，纳秒级的 p50 只作量级参考。
- `=2` 的全量对账按 Director 当前视图扫描等级表和 owner 表，开销随已加载
  区块数增长，是刻意的对照实现，不能当正式路径。

## 16. 岛的实施计划第 10 步 d 段：多岛的测量和缺省值（2026-11-18）

这一节回答三个问题：一个岛时多岛模式有没有退化；玩家分散时并行带来多少；一个特别重的
岛是不是只拖慢自己。并据此定 `islands` 和 `island_threads` 的缺省值（`docs/configuration.md`
「岛的 tick 线程」「多岛」）。

### 16.1 先补的盲点

- **混合驱动下主控的剖析**：以前家岛落后（不在主控手里）的那几刻，主控这一段记进一份
  不进报告的备用剖析器，报告里少了这些刻。现在混合驱动下打报告的就是主控自己的剖析器：
  主控的各段每刻都记；各岛的子段在岛交回时并进来，其余样本在打报告前并进来；报告末尾每个
  岛一行（`island N chunks= players= entities= ticks= tps= busy mean/p50/p99/max dropped=
  owed=`），岛不在手里时也有它这段时间跑完的刻数和耗时（主控在岛落座时记）。报告头多了
  「over X s」，TPS 按报告覆盖的墙上时间算。
- **交接两半**：`island_handoff` 以前每刻只记派出那一半、一刻一条。现在按岛记：派出到线程
  开跑（线程空着时），加上主控在等时岛跑完到主控接着干活；每个岛每刻一条。全部线程都忙、
  岛进了公共队列时，派出到开跑这段另记 `island_queue_wait`，不算交接。追赶时等岛的时间也
  不再算进 `master_busy`。
- **新指标**：`island_unify` / `island_divide`（整个世界的命令拼 / 拆，每次一条），
  `island_dropped_ticks`（岛落后超过 2 秒丢掉的刻）。测试
  `profiling_covers_every_master_tick_and_every_island_tick` 钉住「主控每刻进报告、每个岛
  每刻一条耗时和一条交接」，改坏确认：把家岛落后时的记录挪回备用剖析器、或者只记派出那半，
  都会失败。
- **压测场景的假玩家从没被送到各组**：14.1 说压测钩子用控制台 `/tp` 把第 `i` 名送到第
  `i % K` 组，但控制台的 `/tp <玩家> <x> <y> <z>` 要求来源有位置，报
  `permissions.requires.player`（这条检查 11-08 就在），所以 `islands-K` 一直是全部玩家在
  第 0 组、只有机器和掉落物分在各组。第 14 节的基线和 `performance-optimizations.md` 第 22 节
  的 `islands-8` 数字都是这样量的。现在钩子直接放置玩家（`command::place_player`，和 `/tp`
  同一段移动），岛不在手里时下一刻再试。
- **压测里撞出的 panic**：`islands-8`、8 条线程、假玩家进服时世界线程 panic「交回还没处理完
  就拆岛」。原因和修法见 `island-implementation-plan.md`「第 10 步 d 段的实测」；修好后下面的
  数字是重跑的。

### 16.2 场景、配置和怎么测

`tools/mc-bamboo-loadtest/compare-islands.sh`（汇总 `summarize-islands-compare.py`）：同一个
release 二进制，只换 `BAMBOO_ISLANDS` 和 `BAMBOO_ISLAND_THREADS`；每轮里 5 种配置各起一个
全新进程，轮与轮之间正反交替（A-B-C-D-E / E-D-C-B-A），每次 30 秒，只取全部假玩家进服 2 秒
以后的 5 秒报告，取中位数。每次开始和结束记 `uptime`，下表的「负载」是这一场景全部运行的
1 分钟负载范围。机器是 14 核（10 性能 + 4 能效）的 M4 Pro，**测量时同一台机器上别的任务在
编译**，1 分钟负载在 3 到 78 之间跳。所以只比同一轮里的相对差距。

| 场景 | 内容 |
|---|---|
| `islands-1` | 一组：10 名游走的假玩家、九台机器、256 个掉落物（第 14 节） |
| `islands-4` / `-8` / `-16` | 同样的组 4 / 8 / 16 个，沿 x 轴每隔 64 个区块，第 `i` 名假玩家放到第 `i % K` 组 |
| `islands-heavy-4` | `islands-4`，第 0 组另外多放 3 万把不能堆叠的钻石剑（`HEAVY_ITEMS=30000`），这一组单独就跑不满 20 TPS |
| `islands-shuttle` | 8 名站着的假玩家排成一列（相邻隔 30 个区块，并成一个岛）；每 400 刻单数号的人走开 200 个区块、再回来，量拆合 |

配置：`off-t1` = `islands = false`、1 条线程（多岛之前的缺省）；`on-tN` = `islands = true`、
N 条线程。4 轮（`islands-shuttle` 两轮、每次 90 秒）。

「每刻耗时」是主控一刻从开始到结束的墙上时间（`tick_total`）：多岛关着时主控等唯一的岛
回来；多岛开着时主控等到全部岛回来或者截止时间，所以它也是「全部岛的这一刻都做完」的
时间，但被截止时间封顶。「TPS」是主控的；多岛时每个岛自己的 TPS 另列。CPU 是进程 CPU
时间除以墙上时间（用了几个核）。

### 16.3 一个岛时有没有退化

`islands-1`，4 轮（负载 4–40）：

| 配置 | TPS | p50 | p99 | 最大 | 均值 (ms) | 逐轮均值比（对 `off-t1`） | CPU |
|---|---:|---:|---:|---:|---:|---|---:|
| off-t1 | 19.98 | 1.44 | 14.68 | 32.9 | 2.83 | 1 | 0.08 |
| on-t1 | 19.99 | 3.54 | 27.26 | 64.0 | 5.16 | 2.34 / 0.91 / 2.11 / 0.96 | 0.11 |
| on-t2 | 20.00 | 3.41 | 28.31 | 34.8 | 5.10 | 2.94 / 0.96 / 2.12 / 0.72 | 0.12 |
| on-t4 | 20.00 | 2.69 | 21.50 | 33.2 | 4.06 | 2.70 / 0.78 / 2.11 / 0.45 | 0.09 |
| on-t8 | 19.99 | 2.69 | 23.07 | 33.2 | 4.12 | 1.79 / 1.06 / 1.96 / 0.80 | 0.11 |

比值在 0.45 到 2.94 之间跳，是**整台机器的快慢状态**，不是多岛的开销：慢的那几次主控
（`master_busy`）和岛（`island_busy`）一起变慢 2.5–3.5 倍、p50 从 1.2 ms 到 4–5 ms，多岛关着的
`off-t1` 第 4 轮也一样（均值 5.69 ms、p50 3.93 ms），而且慢态多出现在负载低（4–8）的几轮
（推测是进程被放到能效核或降频，没有再查）。同一时段的专门 A-B-A-B（`off`、`on-t4` 各两份
配置名，3 轮、每次 20 秒，负载 6–11）：多岛关着 6 次的均值 1.84–2.40 ms（中位数 1.97），
开着 6 次 1.79–5.41 ms（中位数 2.29），其中 4 次的 p50 和关着的完全相同（1.05–1.18 ms），
另 2 次是上面的慢态（p50 1.84 / 4.19 ms，主控和岛一起慢）。

微基准把机器噪声去掉：`island_pool_tests::one_island_hybrid_cost`（release，已加载模式、一名
站着的玩家，两边背靠背不睡，A-B-A 交替 7 轮，跑 3 遍，负载 30–58）：多岛关着每刻 21–54 µs，
开着每刻多 **中位数 10.1 µs**（21 轮范围 −9 到 +30 µs），是混合驱动自己的记账（分区器、
截止时间、落地和追赶的检查、按岛的交接记录）。按 `islands-1` 每刻约 2 ms 算是 0.5%。

**结论**：一个岛时多岛模式每刻约多 10 µs，压测里看不出退化；逐轮的大幅波动来自机器状态，
两种配置都有。没有排除「多岛开着的进程更容易被放到慢核上」，这一点留给第 11 步在安静的
机器上复核。（第 11 步已复核：齐步、没有 tick 线程的精确模式同样出现这种慢态，和多岛无关，
见 17.4。）

### 16.4 分散时并行带来多少

每个场景 4 轮的中位数（`islands-8` 的 `on-t8` 有一轮是修 panic 之前跑的、作废，只有 3 轮）：

| 场景（负载） | 配置 | TPS | p50 | p99 | 最大 | 均值 (ms) | 均值比中位数 | CPU | 交接 p50 / p95 (µs) | 排队 (ms) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---|---:|
| `islands-4`（3–28） | off-t1 | 19.99 | 5.50 | 61.87 | 81.8 | 9.55 | 1 | 0.24 | — | — |
| | on-t1 | 20.03 | 5.64 | 44.04 | 53.2 | 9.14 | 0.97 | 0.23 | 9 / 24 | 4.98 |
| | on-t2 | 20.00 | 2.49 | 27.26 | 49.3 | 4.18 | 0.53 | 0.23 | 8 / 24 | 1.89 |
| | on-t4 | 20.00 | 1.77 | 14.68 | 34.9 | 2.84 | **0.35** | 0.29 | 16 / 59 | — |
| | on-t8 | 19.98 | 2.16 | 18.87 | 35.5 | 3.51 | 0.47 | 0.29 | 29 / 98 | — |
| `islands-8`（3–44） | off-t1 | 19.92 | 8.78 | 111.15 | 148.7 | 15.83 | 1 | 0.40 | — | — |
| | on-t1 | 20.00 | 9.96 | 50.33 | 54.6 | 15.64 | 0.98 | 0.40 | 8 / 20 | 8.87 |
| | on-t2 | 20.02 | 6.29 | 46.14 | 53.7 | 9.70 | 0.61 | 0.45 | 8 / 22 | 4.93 |
| | on-t4 | 20.01 | 6.55 | 37.75 | 56.1 | 9.31 | **0.54** | 0.58 | 13 / 311 | 3.93 |
| | on-t8 | 20.01 | 5.24 | 31.46 | 52.5 | 7.53 | 0.43 | 0.63 | 31 / 4194 | — |
| `islands-16`（7–71） | off-t1 | **17.08** | 30.41 | 327.16 | 532.5 | 49.30 | 1 | 0.75 | — | — |
| | on-t1 | 20.00 | 23.07 | 50.33 | 66.9 | 30.14 | 0.69 | 0.76 | 9 / 28 | 19.28 |
| | on-t2 | 20.00 | 10.49 | 50.33 | 58.4 | 16.65 | 0.39 | 0.81 | 8 / 27 | 8.83 |
| | on-t4 | 19.99 | 6.55 | 46.14 | 53.6 | 10.15 | **0.23** | 0.89 | 8 / 57 | 4.44 |
| | on-t8 | 19.99 | 9.44 | 37.75 | 53.9 | 12.83 | 0.21 | 1.05 | 98 / 7078 | 4.14 |

（「排队」是 `island_queue_wait` 的均值，没有一次排队的格子是「—」。多岛开着时 p99 和最大值
被 50 ms 的截止时间封顶：主控不等过了截止时间的岛，岛自己追赶。）

- **并行的收益随组数涨**：4 条线程时每刻均值是多岛关着的 0.35 / 0.54 / 0.23 倍；`islands-16`
  多岛关着时整服只有 17 TPS、p99 327 ms，开着全部 20 TPS。
- **1 条线程也有用**：`islands-16` 的 0.69 倍来自「主控不等慢岛」和各岛自己追赶，岛轮流用
  一条线程（排队 19 ms）。
- **CPU**：总 CPU 和多岛关着时差不多（`islands-16` 0.75 → 0.89 核），同样的活摊到了几条线程上。
- **线程数**：4 条和 8 条差别不大（`islands-16` 0.23 对 0.21），8 条时交接的 p95 在机器忙时到
  4–7 ms（14 核的机器上还有别的编译任务，线程被唤醒得慢）。这是缺省取「核数的一半」而不是
  「全部核」的依据之一。
- **每岛**：报告里每个岛的 TPS 全部 19.9–20.1，`island_dropped_ticks` 0。

### 16.5 重岛是不是只拖慢自己

`islands-heavy-4`（第 0 组多 3 万个掉落物，4 轮，负载 5–78）。多岛关着时整服 TPS 9.48、每刻
均值 124 ms；多岛开着时主控 TPS 全是 20，各岛自己的 TPS（4 轮逐轮）：

| 配置 | 重岛 TPS | 另外三个岛 TPS | 丢刻事件（逐轮） | CPU |
|---|---|---|---|---:|
| on-t1 | 7.19 / 15.20 / 6.74 / 14.18 | **7.39 / 15.18 / 7.53 / 14.18** | 32 / 16 / 33 / 20 | 0.82 |
| on-t2 | 14.48 / 15.67 / 14.20 / 6.15 | 20.01 / 20.00 / 20.00 / 20.01 | 4 / 3 / 4 / 10 | 1.14 |
| on-t4 | 15.18 / 15.80 / 14.84 / 4.78 | 20.00 / 19.99 / 20.00 / 20.01 | 4 / 3 / 4 / 11 | 1.15 |
| on-t8 | 14.17 / 15.59 / 15.27 / 11.20 | 20.01 / 20.01 / 20.03 / 20.00 | 4 / 3 / 4 / 7 | 1.14 |

- **2 条线程起，重岛只拖慢自己**：另外三个岛稳在 20 TPS，丢刻全是重岛的（落后超过 2 秒丢掉
  欠的刻）。重岛自己的 TPS（约 15）比多岛关着时整服的 9.5 还高，因为它不再背着另外三组。
- **1 条线程时不成立**：重岛一刻 60–90 ms 占着唯一的线程，另外三个岛排在它后面，四个岛一起
  掉到 7–15 TPS、一起丢刻。这是 `island_threads` 缺省至少 2 的依据。
- 重岛 TPS 逐轮在 5 到 16 之间跳，跟着机器负载走（第 4 轮负载最高）。

### 16.6 拆合和整个世界的命令

- **拆合**（`islands-shuttle`，`on-t4` 两轮各 90 秒，负载 9–10）：每轮合并 6 次、拆分 6 次；
  合并每次均值 0.89 / 0.93 ms（最大 1.0 ms），拆分 3.20 / 2.80 ms（最大 5.5 ms）；拆开的每段约
  441 个区块，主体约 3000 个。这两轮主控每刻的最大值 58 ms，多岛关着时的同场景 43–55 ms。每刻均值和 p50 两种配置在噪声内（1.04 / 1.20 对 1）。
- **整个世界的命令**（`WORLD_COMMAND_EVERY=100`：每 100 刻从控制台发一次
  `/defaultgamemode survival`，它属于要拼的那 7 条；`on-t4` 两轮，负载 5–6）：

  | 场景 | 已加载区块 | 拼 (ms) | 拆 (ms) | 合计每 1000 区块 (ms) | 那一刻主控最大 (ms) |
  |---|---:|---:|---:|---:|---:|
  | `islands-8` | 4170 | 11.45 / 11.83 | 15.27 / 15.96 | 6.4 / 6.7 | 47.7 / 46.5 |
  | `islands-16` | 8130 | 19.09 / 19.48 | 30.04 / 31.75 | 6.0 / 6.3 | 93.1 / 91.2 |

  第 10 步 c 段估计的「每 1000 个已加载区块约 6 ms 起」成立：拼加拆合计 6.0–6.7 ms，和区块数
  成正比。`islands-16` 那一刻主控要 91–93 ms，超过一刻；所以这 7 条命令（只有 OP 能用）在
  大世界里每发一次就让全服顿一下。

### 16.7 判死有没有误判

正常负载下（上面全部运行，含重岛和负载 78 的几轮）**判死 0 次**（`declared dead` 0 条），
缺省 30 秒的时限离重岛最慢的一刻（0.35–0.42 秒）和追赶上限（2 秒）都很远。日志里的 `WARN`
只有两类：主控的「Can't keep up」（多岛关着时是整服过载；开着时零星一两刻，多在假玩家进服、
断开的那几秒），和多岛开着时重岛（以及 1 条线程时全部岛）的「an island can't keep up;
dropping the ticks it owes」。

### 16.8 口径和限制

- 机器不安静，每种配置只有 4 次（拆合 2 次），只看同轮相对差距；绝对数随负载变化很大。
- 每次只取 5 秒的稳态报告，拆合和整个世界的命令的样本数少（每轮 5–6 次）。
- `islands-1` 的慢态（16.3）没有查清是不是和多岛有关；长时间压力和真实玩家轨迹下的拆合
  频率是第 11 步。（都已在第 17 节回答：慢态和多岛无关；真实轨迹下的拆合见 17.3。）

## 17. 岛的实施计划第 11 步：长时间压力和调参（2026-11-18）

这一节回答：缺省配置（多岛开）在真实的聚散轨迹上跑一小时，会不会崩、死锁、不变量失败、
内存只涨不落；拆合多频繁、多贵；`islands-1` 的慢态是不是多岛引起的；分区器的迟滞参数和
`island_threads` 的缺省值要不要改。机器同 16.2（14 核 M4 Pro），同一台机器上别的任务时有
时无，每段都写了负载。

### 17.1 场景：`islands-roam`

`tools/mc-bamboo-loadtest/run-long.sh`（汇总 `summarize-long.py`）起 `islands-roam`：

- **营地**：6 个，3 × 2 的网格、相邻隔 96 个区块；每个营地是 `islands-K` 的一组内容（九台
  机器、256 个掉落物，强制加载约 13 × 13 个区块）。
- **40 名假玩家**（`roam` 移动方式）：在营地里绕着中心 24 格游走 15–90 秒，然后以 33 格/秒
  飞（离地 8 格，开着飞行）到下一个去处：七成是随机一个营地，三成是某个营地外 40–64 个
  区块的野外；被服务端送走就在落脚处待 10–60 秒再走。每次在线 180–480 秒就断开、3–15 秒后
  用同一个名字重连；每 20–60 秒聊一句，每 60–180 秒发一条命令（`/msg` 给随机一名假玩家、
  `/list`、`/me`）。
- **场景每隔一段时间**（按全局游戏时间）：30 秒把随机一人直接放到随机营地（压测钩子）；
  45 秒从控制台 `/tp 甲 乙`；20 秒 `/say`；60 秒 `/time add 1000`；120 秒 `/weather` 雨晴
  交替；90 秒从控制台在一个营地旁 `/setblock` 放、拆一块石头；150 秒 `/gamerule
  random_tick_speed 3/4`；60 秒（以及第一刻）`/defaultgamemode creative`——假玩家得是创造
  模式，否则飞着赶路会因为「悬空太久」被踢（第一次试跑就踢了一批）。`/tp`、`/setblock`、
  `/defaultgamemode` 都在要整个世界的那张表里（计划 4.5），有几个岛时每发一次就拼、拆一次。
- **配置**：缺省（`islands = true`，`island_threads` = 7），视距 8，每 30 秒一份剖析报告，
  每 10 秒记一次进程 RSS、CPU 时间和 1 分钟负载。
- **不变量**：`BAMBOO_PROFILE_ISLANDS=2` 时分区器每刻全量重算对照，世界在每次照做拆合之后
  断言计划 6.2 第 3 条的全部不变量——这一步起 release 构建也查（以前只有调试构建查）。
  这两项每刻在主控上多花约 15 ms（全量重算中位数 3.7 ms / 刻，加上不变量断言），所以
  1 小时那轮的耗时数字偏大；调参（17.6）关掉全量对照（`=1`，只统计）。

### 17.2 跑出来的问题（都已修）

| 现象 | 原因 | 修法 | 测试 |
|---|---|---|---|
| 营地隔 48 个区块时试跑约 7 分钟，开头一两分钟六个营地并成一个岛以后再没拆开（拆分 0 次）；隔 96 个区块时 4.5 分钟里合并 5 次、拆分 0 次、取消待拆分 42 次 | 分区器每当岛里新添一个非空 section（岛里任何地方有人在走）就取消这个岛的待拆分，200 刻的计时一直被清零，人多的大岛永远拆不开 | 只由每 20 刻的连通性检查取消（检查时连上了才取消），拆的时候照旧按当时的连通块拆；并进别的岛也不取消吸收方的待拆分 | `walking_elsewhere_in_an_island_does_not_postpone_its_split`；改坏确认：恢复「新 section 就取消」，测试失败 |
| 试跑约 2.5 分钟世界线程 panic「交回还没处理完就拆岛」 | 第 10 步 d 段只让拆合等回执交回；跨岛搬人（从原来的岛拆出只装这名玩家的一块）和搬落到别的岛上的实体也要拆岛，却没等。收包阶段（进服、移动挂票）触发的照做撞上一刻开头刚收了信的岛 | 两边任何一个回执没交回就不搬，留到这一刻收尾；没搬成的实体记下，下一次照做时再搬；等着搬的人先记进「跨岛途中」 | `a_crossing_player_waits_for_acks_taken_at_the_start_of_the_tick`；改坏确认：去掉搬人前的回执检查，测试在照做那一步 panic，和压测里的一样 |
| 同上修法的第一版：不变量断言「玩家站在岛 0 的区块上，却在岛 19」；同一版里补搬实体时还碰过一次不在主控手里的岛（panic「岛正在 tick 线程上跑」） | 等回执时跳过搬人，但没把他记进「跨岛途中」，不变量检查把一个合法地等着搬的人当成错位；补搬实体时先取了岛再判断它在不在手里 | 先记途中再判断能不能搬；补搬实体先判断岛在不在手里、回执交没交回（都在提交前改好） | 同上一条测试另断言等待时不变量成立 |
| 另有一次（修上面两项之前）不变量断言「玩家跟踪着别的岛的区块」 | **第 12 步查清并修了**，见 18.5 | 确定性测试在正常路径上复现原文：`split_parts` 按瞬时位置分人、`split_ready` 只查视野中心，直接放人后视野没跟上就照做拆分，玩家带着旧岛的跟踪区块被搬到新岛；改成按视野中心分人 + 跟踪范围跨切口就推迟（记 `island_split_deferrals`），3 条回归测试各带改坏确认。断言消息当时补上的定位信息保留 | `a_split_decided_before_a_player_moves_uses_the_live_roster`、`a_respawn_into_a_pending_split_keeps_the_view_on_one_island`、`a_straddling_view_postpones_a_split_only_until_it_follows` |

### 17.3 一小时（缺省配置，全程全量对照）

2026-11-18 13:50–14:51，负载 2–85（中位数 6.5；13:53–14:18 同时在跑全套测试，负载
最高的一段），40 名假玩家，3573 秒的报告：

| 项目 | 结果 |
|---|---|
| 崩溃 / 死锁 / 不变量失败 | **0 / 0 / 0**（分区器的局部不变量失败 0，全量对照 0 不一致，世界的不变量断言 0 次失败） |
| 主控 TPS | 全程 19.33；各份报告中位数 20.00，最低 7.83（负载 85 的那几分钟） |
| 每刻耗时 `tick_total`（含全量对照） | 均值 33.0 ms；各份报告 p50 的中位数 27.3、p99 的中位数 58.7；最大 391 ms |
| 主控自己 `master_busy` | 均值 20.7 ms（其中约 15 ms 是全量对照，见 17.1） |
| 岛 `island_busy` | 均值 9.7 ms，p99 中位数 58.7 ms，最大 420 ms |
| 「Can't keep up」 | 1396 条，几乎全在 13:53–14:18（同时跑全套测试、负载 20–85）；之后 33 分钟 4 条 |
| 岛数 | 各份报告均值的中位数 1.00、最大 5.62；120 份报告里 59 份有过不止一个岛（均值 > 1.05），34 份均值 > 1.5 |
| 合并 / 拆分 | 53 / 55 次（每小时 53 / 55），取消的待拆分 53 次；照做前等了 0–3 刻（均值 0.42） |
| 单次耗时（ms） | 合并 p50 中位数 5.0、均值 10.6、最大 36.6；拆分 p50 中位数 7.3、均值 21.0、最大 162 |
| 整个世界的命令 | 拼 36 次（只有不止一个岛时才拼）：拼 p50 中位数 4.2、最大 125 ms；拆 6.8 / 248 ms |
| 丢刻 / 欠刻 / 判死 | 0 / 报告时刻最大欠 1 刻 / 0 |
| 跨岛搬人 | 6 次（大多数时候只有一个岛，`/tp` 和直接放置都在岛内） |
| 内存（RSS） | 开头 136 MiB，10 分钟 1365，之后 1405–1494 之间来回（峰值 1825），后半小时斜率 −8.9 MiB/h：**涨到已加载约 2.2 万个区块就平了，没有泄漏** |
| 进程 CPU | 0.67 核 |
| 假玩家 | 进服 447 次，进服失败 0、掉线 0；「moved too quickly」29 次（被传送时正在赶路） |

读数：

- **真实的聚散轨迹上，大多数时候只有一个岛。** 路上的人、野外的人和他们身后还没收回的
  区块（卸载有延迟，飞得快时拖一条十几个区块的尾巴）不断把营地连起来，拆开的块很快又
  被下一个过路的人并回去。多岛模式在这种「很多人来回跑」的服务器上并行度有限；它的
  收益在玩家各自待在远处（`islands-K`，16.4）时最大。
- **大岛的拆分贵**：大部分 5–9 ms，但拆两万个区块的大岛时上百毫秒（最大 162 ms，负载
  高时）。原因在第 9 步的实测里就有：按位置的几张表拆分时扫整张表，耗时和岛的总大小
  成正比。拼 / 拆整个世界也一样（最大 125 / 248 ms）。
- **主控是瓶颈**：40 人飞着跑图，主控每刻 5 ms 左右（17.6，不带全量对照）花在 Director
  推进、票和区块交付上，和岛的数目无关。

### 17.4 `islands-1` 的慢态：不是多岛引起的

16.3 留下的问题：`islands-1` 偶尔整体慢 2.5–3.5 倍（主控和岛一起慢，p50 从约 1 ms 到
4–5 ms），没排除和多岛有关。这一步同一时段交替跑（`compare-islands.sh`，每次 20–25 秒、
全新进程）三种配置：`lock-t0`（`islands = false`、`island_threads = 0`，齐步，根本没有
tick 线程）、`off-t7`（一个岛、分离驱动、7 条线程）、`on-t7`（缺省，多岛开）。4 组共
40 次，负载 2.8–70.8，其中两组另外起 0 或 6 个空转的 shell 进程占核：

| 配置 | 次数 | 慢态（p50 > 2 ms）次数 | 每刻均值（ms，逐次） |
|---|---:|---:|---|
| `lock-t0` | 10 | 7 | 6.84 4.41 4.45 4.01 1.75 5.49 4.80 1.75 5.37 1.91 |
| `off-t7` | 12 | 11 | 6.83 5.28 6.78 6.69 6.41 5.91 6.72 6.86 6.73 4.54 5.57 1.99 |
| `on-t7` | 18 | 15 | 6.63 7.01 3.54 4.72 6.67 6.71 6.42 6.46 6.68 6.73 5.37 1.96 1.78 5.34 3.79 5.17 5.63 2.60 |

- **齐步、没有任何 tick 线程的精确模式也有同样的慢态**（10 次里 7 次），三种配置慢态的
  比例相近（70% / 92% / 83%），同一组里相邻的两次（不同配置）多半一起快、一起慢。
- 慢态时主控（`master_busy`）和岛（`island_busy`）一起慢 3–5 倍；主控这一段的工作量和
  岛无关，只能是 CPU 本身慢了（核的频率或者被排到能效核上）。和负载高低没有固定关系：
  第一组负载 3–7 时全是慢态，后面几组负载 3–5 时又是快态；起空转进程占核也没有让它稳定
  变快或变慢。
- **结论：慢态是这台机器的调度 / 频率状态，和多岛无关，不用修。** 比较一个岛时的开销
  只能看同一时段交替的相对差距或者微基准（16.3 的每刻约 10 µs）。

### 17.5 `island_threads` 的缺省值：低负载时复测

`compare-islands.sh`，`islands-8` / `islands-16`，`on-t2 / t4 / t7 / t8` 交替 2 轮、每次 30 秒
（13:41–13:49；`islands-8` 两轮和 `islands-16` 第一轮负载 2–5，`islands-16` 第二轮负载
升到 13–28，作废）：

| 场景 | t2 | t4 | t7（本机缺省） | t8 |
|---|---:|---:|---:|---:|
| `islands-8` 每刻均值（ms，两轮） | 11.59 / 11.87 | 10.34 / 9.85 | 9.87 / 9.62 | 9.15 / 9.22 |
| `islands-8` 交接 p95（µs） | 25 | 492–524 | 3670 | 4194–4719 |
| `islands-16` 每刻均值（第一轮） | 16.82 | 11.77 | 10.43 | 10.13 |

低负载时线程越多越快，但 4 条以后收益很小（`islands-8`：t4 → t8 只快 10%；`islands-16`：
t7 和 t8 差 3%），交接的尾延迟随线程数涨（唤醒的线程多了）。和 16.4 在忙的时候量的结论
一致：**缺省「逻辑核数的一半、夹在 2 到 8」不改**。

### 17.6 调参：分区器的迟滞参数、合并拆分的频率和等待

`tools/mc-bamboo-loadtest/compare-roam.sh`：`islands-roam` 三组参数同一时段交替
（A-B-C-C-B-A，15:00–16:00），每次 10 分钟、全新进程，`BAMBOO_PROFILE_ISLANDS=1`（只统计，
不带全量对照）。`base` 是缺省（合并距离 2、拆分距离 4、拆分迟滞 200 刻）；`delay60` 把
迟滞改成 60 刻（`BAMBOO_ISLAND_SPLIT_DELAY=60`）；`split3` 把拆分距离改成 3
（`BAMBOO_ISLAND_SPLIT_DISTANCE=3`，合并和拆分之间不再留余量）。

| 配置（轮） | 负载 | 每刻均值 / p99 中位数 / 最大（ms） | 主控 / 岛均值（ms） | 岛数（报告均值的中位数） | 合并 / 拆分（每小时） | 取消的待拆分 | 拆分 均值 / 最大（ms） | 合并 均值 / 最大（ms） |
|---|---:|---|---|---:|---|---:|---|---|
| base（1） | 3.1 | 17.1 / 50.3 / 62 | 5.10 / 6.40 | 1.85 | 145 / 114 | 3 | 8.8 / 38.6 | 5.6 / 17.2 |
| delay60（1） | 3.7 | 17.7 / 54.5 / 114 | 5.06 / 7.54 | 1.52 | 120 / 95 | 1 | 12.7 / 75.0 | 6.2 / 30.9 |
| split3（1） | 5.2 | 20.8 / 54.5 / 277 | 5.72 / 7.78 | 1.88 | 120 / 101 | 1 | 14.1 / 71.7 | 6.3 / 29.1 |
| split3（2） | 10.1 | 19.9 / 54.5 / 121 | 5.64 / 7.55 | 1.82 | 114 / 107 | 7 | 17.2 / 82.4 | 12.0 / 41.8 |
| delay60（2） | 4.1 | 16.5 / 50.3 / 108 | 4.74 / 6.89 | 1.97 | 88 / 69 | 2 | 22.1 / 76.3 | 12.6 / 45.6 |
| base（2） | 23.1 | 21.5 / 54.5 / 84 | 5.82 / 9.91 | 1.47 | 95 / 63 | 3 | 12.2 / 64.5 | 5.1 / 27.8 |

六次全部 20 TPS，丢刻 0、判死 0，欠刻在报告时刻最多 3 刻。

- **迟滞 200 → 60 刻没有让岛变多、拆得更勤**：拆分次数反而在同一个范围（每小时 69–95 对
  63–114）。取消的待拆分每次只有 1–7 个（修了 17.2 第一行之后，待拆分几乎都等到了），
  说明拆不开的原因是连通（几处之间一直有人把它们连着），不是等得太久；缩短迟滞只会在
  有人短暂离开又回来时多拆合几次。**不改。**
- **拆分距离 4 → 3**：岛数、拆合次数在噪声内，每刻均值两次都比 `base` 第 1 次高（20.8 /
  19.9 对 17.1，但 `base` 第 2 次负载 23 时也有 21.5），拆合的单次耗时没有变小；合并和拆分
  之间不留余量还会让在边界上来回的人反复拆合。**不改。**
- **合并距离**没有单独试：它是「不同岛的已加载区块不相邻」的余量（计划 3.1），改小只会
  让更近的两群人分开，而这个场景里限制岛数的是路上的人，不是两群人离得近。
- **合并拆分的频率上限**：现在没有显式的上限，频率由迟滞（200 刻）和每 20 刻一次的连通性
  检查决定。长时间轨迹上每小时合并、拆分各 50–150 次，照做前最多等 3 刻（均值约 0.4 刻，
  17.3），单次耗时大多几毫秒；没有需要再加上限的证据。
- **会不会因为参数改坏 17.2 的修复**：三组参数都跑满、不变量（分区器局部不变量）0 失败。
- **线程数**：见 17.5，不改。

结论：**分区器的三个参数（合并 2、拆分 4、迟滞 200 刻）和 `island_threads` 的缺省都不改**；
这一步改的是迟滞的取消规则（17.2 第一行），它是正确性问题，不是参数。它的前后对比：同一个
场景（营地隔 96 个区块）修之前 4.5 分钟合并 5 次、拆分 0 次、取消 42 次，岛数的中位数 1.0；
修之后 20 分钟合并 20 次、拆分 17 次，岛数的中位数 1.12（全程全量对照），关掉全量对照的
十分钟一次里每小时合并 88–145 次、拆分 63–114 次，岛数中位数 1.5–2.0。

### 17.7 口径和限制

- 跨报告的分位数是「各份报告的分位数再取中位数 / 最大」，不是全程精确的分位数
  （`summarize-long.py` 的说明）。
- 一小时那轮开着全量对照，主控每刻多约 15 ms，耗时偏大；调参的六次关着，耗时和它不能
  直接比。调参每组只有两次、每次 10 分钟，机器负载 3–23，只看同一时段的相对差距。
- 假玩家飞着赶路（33 格/秒），主控在区块交付上的负担比走路的服务器重；`moved too
  quickly` 是被传送时正在赶路的那一下。
- 修 17.2 第二行之前的一次 4 分钟试跑里，不变量断言报过一次「玩家 PlayerId(2) 跟踪着别的岛
  7 的区块 (151, 78)」（这名玩家在岛 0；4 秒前刚有一次拆分，之后没有合并）。没能复现：之后
  同样的场景又跑了 10 分钟（2.5 分钟时撞上 17.2 第二行）、12.5 分钟（撞上第三行）、20 分钟
  和 1 小时，全程断言都没再出现；调参的六次只开分区器的局部不变量，也是 0 失败。可能的原因是一次拆分时用的 section 名单是做决定时的，照做前（岛不在手里或者
  有人正在跨岛时会晚几刻）有人移动了；也可能和第二行同源。断言消息已补上玩家所在区块、
  视野中心、两个区块在分区器里各属哪个岛、还有没有没做的拆合，再出现时能直接定位。
  **第 12 步的结论**：第一种猜测写成确定性测试后确实复现了原文，但根因不是名单过期，
  是「按瞬时位置分人 / 按视野中心查就绪」的口径不一致；已修，见 18.5。第二种猜测
  （与 17.2 第二行同源）不由这次修复覆盖，两者是不同的路径。

## 18. 岛的拆分和整个世界的命令：代价、正确性和主控交付（第 12 步，2026-11-18/19）

这一节回答第 17 节留下的三件事：① 两万个区块的大岛拆一小块要 162 ms，② 要整个世界的
命令拼 125 ms / 拆 248 ms，③ 一次没复现的「玩家跟踪着别的岛的区块」。另加第 17.3 里
「主控每刻约 5 ms 花在 Director、票和区块交付」的构成调研（只调研，不实现）。

### 18.1 怎么量（基准和改前 / 改后口径）

`crates/mc-bamboo-game/src/world/island_split_bench.rs` 两个手工基准（release）：

```bash
cargo test -p mc-bamboo-game --release --lib island_split_bench -- \
    --ignored --nocapture --test-threads 1
```

- 负载：每个已加载区块放一个改过的方块、一个漏斗（方块实体 + 容器）、一个箱子、四条
  计划刻、一个掉落物（`Dense`）；另一套每 4 × 4 个区块才放一套（`Sparse`，更像真实世界）。
  区块表、计划刻、方块实体、容器、实体这些按区块的表在 dense 下都很满，量到的是上界。
- 场景：约 2 万个区块的大岛拆出 400 个区块的一块（边上和中间各一种）、对半拆（各一万）、
  1600 区块的小岛拆出同样 400 块作对照；拼 / 拆世界是 4 × 4900 个区块和
  14000 + 3000 + 3000 三个岛（还有「发起人的岛小」的排列）。每次拆完立刻合回来，
  拼完立刻拆回去，各量 9 轮取中位数；`region/island_split.rs` 的 `lap` 分段计时只在
  `cfg(test)` 生效，正式构建是空函数，所以正式二进制没有计时开销。
- **改前 / 改后的两个二进制**：把 5 个改动里纯测量的那一版（分段计时 + 基准）留着，
  其余算法改动用 `git apply -R` 反掉，共用同一个 `target/` 编译成 `game-before`；再
  `git apply` 回来编译成 `game-after`。两个二进制带的是同一份基准和分段计时，差别只有算法。
  20:05–20:06 同一时段 A-B-A-B… 交替 5 轮，每轮内 9 次取中位数，再取 5 轮的中位数；
  机器 14 核 M4 Pro，负载 9.5–20（另有任务在编译），`uptime` 记在 `.measure/ab-all.log`。
  第 18.4 节的批量重建造了第三个二进制 `game-opt4`，23:43–23:44 同样交替 5 轮
  （负载 19–34，`.measure/quiet-unify.log`）。负载比 17 节那一小时高，绝对值不可直接比，
  只看同一时段交替的相对差距。

### 18.2 改前 / 改后数字（ms，5 轮中位数）

| 场景 | 改前 | 改后 | 比 |
|---|---:|---:|---:|
| 19536 + 400 小块，dense 拆 / 合 | 10.20 / 1.89 | **1.77** / 0.59 | 0.17 / 0.31 |
| 同上 sparse 拆 / 合 | 1.44 / 0.42 | **0.37** / 0.16 | 0.26 / 0.39 |
| 21120 + 400 中间挖一块，dense 拆 / 合 | 13.77 / 2.49 | **2.75** / 0.65 | 0.20 / 0.26 |
| 对半 10000 + 10000，dense 拆 / 合 | 56.67 / 25.58 | **31.87** / 13.35 | 0.56 / 0.52 |
| 对半 sparse 拆 / 合 | 31.59 / 15.52 | **9.29** / 4.31 | 0.29 / 0.28 |
| 1600 + 400 对照拆 / 合 | 2.09 / 0.82 | **0.90** / 0.39 | 0.43 / 0.47 |
| 4 岛 × 4900，dense 拼 / 拆 | 38.98 / 90.35 | **20.52** / 48.65 | 0.53 / 0.54 |
| 4 岛 sparse 拼 / 拆 | 24.10 / 46.38 | **6.81** / 13.21 | 0.28 / 0.28 |
| 3 岛 14000 + 3000 + 3000，dense 拼 / 拆 | 17.57 / 45.20 | **9.72** / 22.23 | 0.55 / 0.49 |
| 3 岛，发起人的岛小，dense 拼 / 拆 | 41.58 / 92.62 | **20.32** / 52.07 | 0.49 / 0.56 |

- **第 1 项目标达到**：两万区块拆出几百区块的一块，dense 从 10.20 降到 1.77 ms
  （目标 < 10 ms），sparse 0.37 ms；对半拆 dense 31.87 ms（改前 56.67），sparse 9.29 ms。
  而且 19536 + 400 的 1.77 ms 和 1600 + 400 的 0.90 ms 只差内容搬动的量，不再和岛的总大小
  成正比。做法是 `pos_map.rs` 的按区块索引（容器 / 方块组件 / 命令方块 / 讲台书）、实体表
  和方块实体的 `by_chunk`、`split_parts` 按 section 枚举 4 × 4 个区块而不是扫整张已加载
  集合；`Chunk` 的高度图 / 天空光源装箱、`LightStorage` 的柱装箱和便宜哈希让搬一个区块
  只搬指针和几次哈希，不再拷近 5 KB。
- **第 2 项目标没达到**：dense 4 岛一次命令共 20.52 + 48.65 ≈ 69.2 ms（目标 < 20 ms），
  3 岛 ≈ 32 ms，小的发起岛 ≈ 72 ms；命令本身 0.04 ms（新指标 `island_world_command`，
  压测里实测），几乎全是拼 / 拆。真实世界更接近 sparse：4 岛 ≈ 20.0 ms、
  大岛 8.5 ms、小发起岛 22.1 ms，仍然压线或略超。第 11 步一小时压测的 125 / 248 ms
  是负载 20–85、内容更密的极端；改后的 3 分钟 `islands-roam` 冒烟（2 万已加载区块、
  负载 5–9）实测 `island_unify` mean 1.37 ms / max 3.56、`island_divide` mean 1.39 /
  max 2.30，因为多数时候只有一个岛、内容也比 dense 稀得多。
- **拆回去不是重新算连通性**：`Islands::unify` 记下每个岛的区块集合、玩家集合、四个
  随机源和时钟差，`divide` 原样按这些名单拆回去（`split_off_island_restoring`），分区器
  不参与。分段计时里没有连通性那一段，耗时全在各类数据按位置 / 按玩家的整批取放。
- **10 分钟 `islands-roam` 端到端复核**（第 12 步收尾，02:46–02:56，40 名假玩家、
  缺省配置、`BAMBOO_PROFILE_ISLANDS=2` 全程全量对照和不变量断言、负载 4.3–15.4）：
  19 份报告、11407 刻、0 崩溃 / 0 死锁 / 0 不变量失败 / 0 判死 / 0 丢刻；
  合并 15 次（mean 3.11、max 11.39 ms）、拆分 11 次（mean 4.88、max **17.28 ms**，
  第 11 步一小时里最大 162 ms）、整个世界的命令 11 次（拼 mean 1.15 / max 5.97，
  命令本身 mean 0.049 / max 0.092，拆 mean 2.15 / max **13.32 ms**，第 11 步一小时里
  125 / 248 ms）；`island_split_deferrals` 19 份报告全是 0，说明新增的推迟没有让忙岛
  一直拆不开（第 11 步那个坑）。已加载区块中位数 21480。汇总见
  `.measure/roam/roam-10min/summary.txt`（工作树内的测量产物，git 忽略）。

### 18.3 拆回去那几十毫秒花在哪

改后 dense「4 岛 × 4900 拆」48.65 ms 的分段（5 轮中位数，正式构建不计时）：

| 段 | ms | 说明 |
|---|---:|---|
| `BlockTicks` | 16.8 | 方块 / 流体两条 `BTreeMap<TickOrder, …>` 全队列扫描，按位置挑出要搬的刻，再逐条插进新队列 |
| `Entities` | 7.7 | 按 `by_chunk` 子索引取实体，逐条 `unindex_sub` / `grid_remove` / `insert_row_quietly` |
| `Chunks` | 7.5 | `ChunkStore::split_off`：每个区块柱的方块、光照两层、版本号、原样标记、已加载集合 |
| `BlockEntities` | 6.5 | 按区块的位置索引取内容，三份下标清单（`order` / `pending` / `due`）仍按整张表走 |
| `Containers` | 5.1 | `PosMap::split_off_chunks`，按位置建新树 |
| `TickLevels` | 2.6 | 档位表按区块逐个取；有序集合整批拆 |
| `checks` | 1.6 | 两部分的已加载区块不相邻断言（每个搬走的区块问 24 个邻居） |

sparse 的总数只有 13.2 ms，其中 `Chunks` 6.3、`TickLevels` 2.6、`checks` 1.6 ——
内容相关的段都跟着被搬的内容走了，剩下的主要是「按已加载区块数」的段。

### 18.4 第 2 项继续优化：批量重建计划刻队列

`TickQueue::split_off` 原来对整条 `BTreeMap` 做 `retain`、把搬走的刻逐条 `insert` 进新树。
它只在 tick 边界的拆合里走，可以整批重建：搬走的多（≥ 1/8）时把有序条目分成两份升序
`Vec`、用便宜哈希判成员、两边都整批建树；搬走的少时仍走原来的就地删（不为几条刻建
散列集合）。排刻热路径一点没变。单元测试 `island_split_rebuilds_both_sides_identically_at_either_size`
在两种规模下都比「从没拆过」的参照逐条相同，改坏确认把成员判定改成恒假时两种规模都失败。

23:43–23:44 同一时段 A-B 交替 5 轮（负载 19–34，噪声比 18.2 大）的效果：

| 场景 | 再做之前 | 批量重建后 | 比 |
|---|---:|---:|---:|
| 对半 20000 区块 dense 拆 | 33.9 | 29.2 | 0.86 |
| 4 岛 × 4900 dense 拼 / 拆 | 24.4 / 59.4 | 22.2 / 50.8 | 0.91 / 0.86 |
| 3 岛 dense 拆 | 30.4 | 24.5 | 0.81 |
| 4 岛 sparse 拼 / 拆 | 7.1 / 14.1 | 7.3 / 14.6 | 1.03 / 1.04 |
| 2 万区块拆 400 块 dense | 2.66 | 2.94 | 1.10（噪声内） |

**收益明显变小了**：dense 的整个世界命令从 ≈ 84 降到 ≈ 73 ms，sparse 没有改善；再往下
要改的是结构，不是某一张表的常数（见下）。按第 12 步的取舍，到这里停。

**剩下的瓶颈和要改的结构**：命令语义要求它看到整个世界一个岛（4.5 的范围表 12 条命令
不变），现在的实现是把每个岛的 `Region` 整个并进发起人的岛、执行完再整个拆回去，
等于把 2 万个区块的所有表搬两遍，下界就是 O(已加载区块数)。要真正进 20 ms，得让命令
不再搬全部数据：例如把「整个世界」做成一层只读视图（按位置路由到各岛的表，写走一次
扇出），或者让这几条命令只作用于涉及的几个岛，并在命令解析阶段就判断范围。后者会改
4.5 的范围语义，这一步按任务书不做，列作建议。**另一个便宜的方向**：`unify` / `divide`
按岛逐个合并 / 拆分，每个岛都要把发起人的整张表碰一遍；改成一次把全部岛按归属切成
K 份可以省掉重复的整表扫描，但要重写 `Islands::unify` / `divide` 和全部的「拆合不改内容」
对照，代价不小。

### 18.5 第 3 项：那次不变量失败查清了，是真问题

第 17.7 的第一种猜测（「拆分用做决定那一刻的名单、照做前有人移动了」）写成确定性测试后
**在正常路径上就复现了 17.7 的原文**：`玩家 PlayerId(1) 跟踪着别的岛 0 的区块 (-3,-3)
（玩家在 (0,0)、视野中心 (0,0)……还有没做的拆合：true）`。这个窗口正式运行也走得到：
死亡重生在岛的这一刻里调 `command::place_player_at_respawn`（`player_respawn.rs`），它
直接把玩家放到任意位置、可能跨岛、不拼整个世界；压测钩子直接放人也是同一条路径。

根因不是名单过期：`apply_split` 在照做那一刻用 `split_parts` 重新收集，所以名单是新的；
但 `split_parts` 按**瞬时位置**分人，而 `split_ready` 只查**视野中心**。直接放人先改位置，
视野要到岛下一次 tick 才跟上；这中间照做拆分时位置与视野中心分在切口两边，玩家被算进
拆出去的一边，随后 `relocate_players` 把他连同旧岛的跟踪区块搬进新岛。那片区块之后的
方块更新只发给新岛自己的玩家，他会永久漏包，所以**不能靠放宽不变量断言来遮**。

修法（`world/island_runtime.rs`）：`split_parts` 按**视野中心**（正在跟踪的区块）分人；
`split_ready` 还要求每名玩家跟踪范围里没有任何一格落在切口另一边，否则推迟拆分、记一条
新指标 `island_split_deferrals`（`summarize-long.py` 打印总数），留给下一次连通性检查按
当时的连通块重新判；「跟踪区块属于本岛」的断言保持严格。推迟有界：视野跟上下一刻就拆，
测试断言 6 刻内消失；推迟计数让长压测能看出有没有忙岛因此永远拆不开（第 11 步那个坑）。

三条确定性测试（都在 `world/island_runtime_tests.rs`，各带改坏确认）：
① 拆分决定与照做之间直接放人；② 重生放置路径（`player_move::place_player`）；
③ 把视野钉在切口上，断言推迟 1 次、6 刻内消失。改坏钩子 `Master::split_by_position`
把分人口径改回瞬时位置并跳过视野检查：① ② 报出 17.7 的原文，③ 当场拆、推迟计数为 0。

**第二种猜测**（和第 17.2 第二行「搬人没等回执」同源）不由这次修复覆盖，两者是不同的
路径：那次修的是「回执交回前不能拆岛」（否则 panic「交回还没处理完就拆岛」），
管的是拆合的时机；这次是「玩家该分到哪一边」，管的是归属。17.2 的修复仍然必要，
本次改动没有动它，两条回归测试都还在。报告里不要写成「第二种猜测已被覆盖」。

### 18.6 第 4 项：主控每刻约 5 ms 的构成（只调研，不实现）

数据：`islands-roam` 3 分钟冒烟（40 名假玩家、2 万已加载区块、缺省配置、
`BAMBOO_PROFILE=30`、负载 5–9），最后一份 30 秒 / 600 刻的剖析报告。第 17.3 说的
「主控每刻 5 ms」在这一轮是 `master_busy` mean 14.7 ms，其中约 6.9 ms 是
`BAMBOO_PROFILE_ISLANDS=2` 的全量对照和不变量断言（关掉后 17.6 里是 5 ms 左右）。
按下表把「和岛数目无关、都在主控上」的段拆开（每刻均值，ms）：

| 段 | mean | p95 | 在哪 |
|---|---:|---:|---|
| `inbox`（父阶段） | 7.29 | 10.49 | 收包、票表变化、Director 的 `pump`（含分区器增量） |
| `flush`（父阶段） | 6.12 | 7.34 | 出站刷出、压缩后的写出 |
| `tick_tail`（父阶段） | 4.31 | 4.72 | 收尾、存盘编排、欠刻 |
| `ticket_update`（子段） | 0.62 | 1.18 | 票表 `TicketOp` + `run_updates` + 消费等级变化 |
| `director_events`（子段） | 0.07 | 0.18 | Director 处理事件、派任务、写信箱 |
| `delivery`（父阶段，混合驱动下只含与岛并行的那段） | 0.94 | 1.18 | Director 每刻推进 |
| `delivery_light_finish` | 0.67 | 2.88 | 交付 / 收回前强行算完光照 |
| `deliver_storage` + `deliver_tables` | 0.34 | 1.05 | 区块柱和各张表放进 region |
| `reclaim_storage` + `reclaim_tables` | 0.24 | 0.79 | 收回的盒子与按位置的表 |
| `levels_update` | 0.27 | 0.52 | 一批交付 / 收回后增量重算 `TickLevels` |
| `encode_body` + `make_frame` | 0.25 | 0.53 | 编区块包体、拼帧（在主控 / 岛线程上） |
| `compress_frame` | 0.97 | 2.62 | 共享帧压缩，**在连接任务里，不进 `tick_total`** |
| `director_ack` / `mail_sort` / `return_boxes` | 0.04 | 0.09 | 回执、信箱排序、交还盒子 |

注意：这些父阶段和子段是两套互不重叠的口径（2 节说明），不能相加；`inbox` 里还含
收包和分区器增量，不全是票 / 交付。真正「票 + Director + 区块交付」相关的子段合计约
2.7 ms/刻，剩下的在收包、出站刷出和收尾里。

可行办法和各自的代价（**都没有实现**）：

1. **把区块编码 / 交付挪到岛上或单独的线程**。现在岛在 tick 线程上跑，但票表、Director、
   区块信箱和 `deliver_*` / `reclaim_*` 都在主控；`encode_body` / `make_frame` 已经在
   连接任务里（`compress_frame` 明确不进 `tick_total`）。把编码整个挪出去，主控只剩
   「投信」和「收信」，理论上能省 `encode_body` 0.21 + `make_frame` 0.03 ms/刻，
   但区块内容是岛的 `ChunkStore`，跨线程要么复制（几 KB/区块）要么加锁，
   编码又要读光照和版本号；共享帧按引用展开的现有设计要改成带所有权的消息。
   **代价大、收益小**，不值得先做。
2. **把票表等级传播和 `TicketTable::run_updates` 挪到岛上**。票是全局的（玩家跨岛、
   强加载票可以落在任何位置），按岛分片要处理跨岛的票传播边界；17.2 的长压测里
   `ticket_update` p95 1.18 ms，不是主要瓶颈。**改的是 Director 的核心不变量**，
   风险最大、收益有限。
3. **让 `inbox` / `flush` / `tick_tail` 里的串行段并行**。这三个父阶段合计 17.7 ms/刻，
   远大于票和交付；但它们含收包（顺序敏感）、出站刷出（按连接分片）和存盘编排，
   和「岛的数目无关」不是同一件事。按玩家 / 连接分片出站刷出可能比动 Director 便宜，
   需要单独量 `flush` 的构成（现在只有一个父阶段，没有子段）。
4. **降低交付 / 收回的批次频率**（批量更大、更少次）。`delivery_light_finish` 和
   `deliver_*` / `reclaim_*` 都跟着批次数走；飞行场景里每刻都在装卸，批量调大能少几次
   全量重算，但会推高 `chunk_latency_us`（玩家看到新区块更晚），要按设计稿 1.2 的
   抖动口径和读盘延迟一起权衡。
5. **先量再动**：给 `inbox` / `flush` / `tick_tail` 补子段计时（和 `delivery` 一样按
   「每刻合计」记），把「5 ms」拆成可归因的几段。这是唯一零行为风险的一步，
   建议放在任何并行化之前。

**结论**：第 17.3 那 5 ms 不是「区块交付」一项，主要是主控的串行收包 / 刷出 / 收尾，
加上票表等级传播与 Director 推进；区块编码和压缩已经在别的线程里，挪动它们的收益
最多 0.25 ms/刻，却要改共享帧和 `ChunkStore` 的所有权。**不建议这一轮动结构**，
先补子段计时再判断。

### 18.7 口径和限制

- 18.2 / 18.4 是微基准，不是服务端整刻停顿：基准只调 `split_off` / `absorb` /
  `unify` / `divide`，不带收包、出站、不变量断言；真实一刻里这些还要排在主控的串行段里。
- 两个二进制共用同一份基准和分段计时，但**改前**那版是「第 11 步 main 的算法 + 新加的
  计时」，和 17.3 一小时压测的二进制不是同一个（那一轮之后 main 又合入了死亡 / 重生）。
  17.3 的 125 / 248 ms 只能当历史背景，不能当同一负载的改前数字。
- 18.2 负载 9.5–20，18.4 负载 19–34；同一时段的 A-B 交替是有效的相对比较，
  跨表（18.2 对 18.4）的绝对值不要直接比。
- 18.6 用的是前任留下的 3 分钟 `islands-roam` 冒烟，不是 10 分钟长压测；
  `BAMBOO_PROFILE_ISLANDS=2` 开着，全量对照每刻多约 6.9 ms。
- 第 2 项「20 ms」是目标不是硬线；dense 上界仍远超，sparse（更接近真实世界）压线。
  没删任何用例、没放宽比较；齐步和精确模式的逐位对照、`BAMBOO_TEST_LOADED=1`、
  探针两种配置都照旧要过。

---

## 19. 命令按需借岛（计划 4.5.1）

第 12 步之后，12 条要整个世界的命令仍把全部岛拼起来再拆回去。4.5.1 改成按解析后的
参数算出涉及的岛集合 `R`，只把 `R` 并进发起人的岛，其余岛只借玩家（七类表）；算不出
来才全拼兜底。本节记实测，设计见 `docs/island-implementation-plan.md` 4.5.1。

### 19.1 微基准

`island_unify_scaling_bench` 加了两档「只借 1 / 2 个岛」，和原来的「全拼」共用同一份
4 岛 × 4900 区块 dense / sparse 场景、同一个 `unify_subset` / `divide` 路径和 9 轮中位数。
release 构建，机器负载 89–185（另有子代理在编译），绝对值只作同一时段内的相对比较。

| 借几个岛 | dense 拼 / 拆 (ms) | sparse 拼 / 拆 (ms) |
|---|---|---|
| 全部 4 岛（改前） | 20.15 / 46.30 | 6.71 / 12.70 |
| 2 岛（家岛 + 1） | 13.19 / 29.93 | 4.46 / 8.45 |
| 1 岛（家岛） | 6.38 / 14.10 | 2.04 / 4.28 |
| 0 岛（不拼，如 `/tp <玩家> <坐标>`） | 0 / 0 | 0 / 0 |

「借 1 个岛」仍有代价：发起人的岛之外还要并进一个岛、做完拆回去。「借 0 个」完全跳过
`unify_subset` / `divide`，只借玩家。

### 19.2 `islands-roam` 10 分钟 A-B-A-B

40 人，`BAMBOO_PROFILE_ISLANDS=2`（全量对照和不变量断言），
`WORLD_COMMAND_EVERY=100`、`PROFILE_SECS=30`、`SAMPLE_SECS=10`，端口 26502–26505，
改前 / 改后两个 release 二进制交替各跑两遍（10:12–10:52，机器负载逐轮 36.7 / 17.6 /
47.8 / 111.7，启动时分别 50 / 36 / 45 / 112；另一个子代理在编译，逐轮负载写进各次
`run.out`）。四次都 0 崩溃 / 0 不变量失败 / 0 判死 / 0 丢刻，主控 TPS 中位 19.97–20.00。

| 轮次 | 版本 | 命令次数 | `island_unify` mean / max (ms) | `island_divide` mean / max (ms) | `island_borrowed_islands` mean / max | 全拼兜底 |
|---|---|---|---|---|---|---|
| A | 改前 | 142 | 3.428 / 31.422 | 5.713 / 34.550 | — | — |
| A | 改后 | 137 | 0.027 / 1.716 | 0.020 / 0.953 | 1.022 / 2 | 0（0%） |
| B | 改前 | 143 | 2.691 / 9.123 | 4.917 / 28.364 | — | — |
| B | 改后 | 140 | 0.039 / 2.011 | 0.032 / 1.638 | 1.029 / 2 | 0（0%） |

新增指标 `island_borrowed_islands`（每次命令借了几个岛）和
`island_world_command_fallbacks`（全拼兜底次数）进 `summarize-long.py`。压测里绝大多数
要借岛的命令一个岛都不用拼（均值 ≈ 1，即只有发起人的岛），`defaultgamemode` 只改全局
默认值按 4.5.1 的表不拼；全拼兜底 0 次。

**口径限制**：两版二进制除了按需借的实现外还差 `island-multi` 合进 main 的死亡 / 重生
改动（改后那份已 `git merge main`，改前那份是分支点 `735523a6`）。两者的命令集合与场景
一致，但绝对值不能直接和 18.2 / 第 11 步一小时压测比；同一时段的 A-B 交替是有效的
相对比较。

### 19.3 第二轮：按候选目标收紧、`/effect` 的规则

第二轮把 `gamemode` / `kill` / `damage` / `/execute` 从「全部玩家 / 全部实体的位置」收紧到
「选择器实际能选中的候选」，并给 `/effect` 加了规则（玩家目标不拼，非玩家候选借它的岛）。
`islands-roam` 的命令组合同时加了这几类：每名假玩家被场景 `op`，它自己发的命令从
`msg` / `list` / `me` 三选一改成六选一，多出 `gamemode creative`、`kill @s`（收到
`player_combat_kill` 就发 `PERFORM_RESPAWN`）、`effect give @s minecraft:speed 5`；场景
另外每 700 刻从控制台 `gamemode creative <某名假玩家>`（别的岛上的人，借他脚下那格的岛）、
每 500 刻 `effect give <某名假玩家> minecraft:speed 5`。其余照 19.2（40 人，
`BAMBOO_PROFILE_ISLANDS=2`，`WORLD_COMMAND_EVERY=100`，`PROFILE_SECS=30`），端口 26520，
10 分钟一次；机器负载启动时 60.2、全程 1 分钟负载中位 26.4、最高 63.8（别的子代理在编译）。

| 类别 | 条数 | 借岛均值 / 最大 | 全拼兜底 |
|---|---|---|---|
| `/gamemode`（自己 + 别的岛上的人） | 26 | 1.192 / 2 | 0 |
| `/kill @s` | 15 | 1.000 / 1 | 0 |
| `/effect give`（自己 + 别的岛上的人） | 34 | 1.000 / 1 | 0 |
| `/execute` | 0 | — | 0 |
| 全部要借岛的命令 | 219 | 1.037 / 2 | 0（0%） |

`island_unify` mean / max 0.082 / 4.254 ms，`island_divide` 0.075 / 3.726 ms（p95 的中位数
都是 0：绝大多数命令只用自己的岛、完全不拼）；主控 TPS 19.99，0 崩溃 / 0 不变量失败 /
0 判死 / 0 丢刻。`gamemode` 借 2 个岛的那几条都是控制台改别的岛上的人；`kill @s` 和
`effect` 一个别的岛都没借。改前同样的命令会按全部玩家脚下 / 全部实体位置算盒，借进有人
的每一座岛。

假玩家的 `moved too quickly`（约 6.7 万条）和 232 次 `multiplayer.disconnect.flying` 踢出
在 19.2 的四次里同样出现（4.0–8.8 万条、259–318 次），是这个场景的假玩家落点和飞行判定的
老问题，和借岛无关；这次的掉线全部是这一种。

## 20. 堆内存构成分析器（`op-memprof`，2026-11-21）

`tools/mc-bamboo-memprof` 是独立于 §2 逐刻剖析器的**堆内存**工具。它把全局分配器换成记账
分配器（`tracker.rs`）：每次分配抓一段调用栈，按「分配点」累计还活着的字节，再按
`owners.rs` 的函数名规则归到大类；`os.rs` 另外读进程工作集 / 私有提交、`HeapWalk` 的忙块与
空闲块、`VirtualQuery` 的地址空间分段和线程栈。`serve` 起的是和命令行版一样的 `Server`，
通过控制文件收 `snap <名字>` / `compact` / `quit`；`report` 把快照按归属和最里层函数打印成表。
符号解析要 PDB：`CARGO_PROFILE_RELEASE_DEBUG=1 cargo build --release -p mc-bamboo-memprof`。
完整用法见 `src/main.rs` 开头和 `run.sh`。

macOS 上（2026-12-22 起）调用栈用 `backtrace` 抓，进程读数来自 `proc_pid_rusage`（工作集一栏是
RSS，私有提交一栏是物理占用），忙块和空闲块来自 `malloc_zone_statistics`，`compact` 调
`malloc_zone_pressure_relief`；符号在 `quit` 时交给系统自带的 `atos` 和 `c++filt`，编译时同样要
`CARGO_PROFILE_RELEASE_DEBUG=1`。地址空间分段和线程栈没有实现，用 `vmmap -summary` 看。

`run.sh <结果目录> [端口] [profile|plain]` 固定种子 20261121、视距 8，一名 `bamboo-loadtest`
假玩家在线 90 s，在「起服后空载 / 在线 / 玩家离开 120 s 后」各取一份读数；`plain` 用不带
分析器的 `bamboo`、只从外面读工作集，是真实进程级读数，`profile` 才做归属细分。记账本身
每块多一个 ≥8 字节的头、另占 76 MB 站点表，所以 `profile` 的进程读数偏大，只看比例和归属。
`PATTERN=stand|walk|fly|wander|roam` 换假玩家的移动方式（默认 `stand`），会走动的 pattern
才会跑图、给两份缓存施加压力；每次运行另把机器可读的在线报告写到
`<结果目录>/bot-<模式>.json`，用它核对两种预算下的区块数和吞吐是否同口径。

实测结论：解析后的结构模板 NBT 是最大头（在线约 318 MB，离开后仍约 318 MB 不释放），其次是
地形缓存（在线约 105 MB、空闲释放后约 13 MB）、地物写缓存（约 39 → 1 MB）、共享 `Worldgen`
（约 20 MB 恒定）、每条生成线程的地物注册表 / 气候树 / 模板池副本。`mc-bamboo-data` 的方块
状态表与注册表是编译期静态数据，落在 image 段（约 72 MB 提交 / 32 MB 常驻），不占堆；
线程栈约 3.5 MB 提交、35 条；每个已加载区块的光照数组在线约 4.9 MB、离开后约 0.07 MB。
`compact` 对每个堆调 `HeapCompact` 后工作集几乎不变（空闲块 182 MB 仍是已提交私有内存），
说明分配器不把空闲块退还给系统，故没有换分配器。两项原型（模板只留外形 + 有界缓存、压缩
区块帧 `shrink_to_fit`）后，不带分析器的 release 服务端在线工作集 588 → 260 MB、离开后
505 → 201 MB。明细表与排序推荐见 `docs/research/memory-profile-op-memprof.md`。

**口径限制**：归属是按函数名匹配的启发式，改函数命名或编译内联会把分配串到别的类；站点表
满到 3/4 后新调用栈都记进 0 号「溢出」分配点；递归解析只保留最里 10 层和最外 22 层；
Windows 和 macOS 以外的平台编得过，但读数全是 0。

### 20.1 续：地物注册表全进程共享（2026-11-22）

两项原型之后，按归属表剩下最大的常驻项是「每条生成线程各 `parse` 一份只读
`feature::registry::Registry`」（在线 / 离开后约 25 MB 常驻，随线程数线性增长）。`Registry`
全是 `&self` 取值、无内部可变状态、`step_index` 在解析期定好，故把它解析进 `Worldgen`
（`Worldgen::shared()` 已全进程一份），`chunk::Generator` 借用 `&'a Registry` 而不再各持一份：
不改世界线程所有权、不改 tick 顺序、不改世界随机源取数次数与地物 index 顺序，结果逐字节不变。
同口径（种子 20261121、视距 8）重测：该归属 25.14 → 0 MB（三个快照都不再出现），共享
`Worldgen` 22.02 → 24.93 MB（吸收唯一一份 registry），净常驻约 −22 MB；`profile` 离开后
tracked live 103.4 → 76.7 MB、`plain` 离开后工作集 181.0 → 157.3 MB、在线 249.0 → 216.6 MB
（在线降幅还含地形 / 地物写缓存的运行间波动，离开后 −23.7 MB 与去重 ≈22 MB 基本吻合）。
对拍 `gen-world --through features`（3538944 方块 / 3545088 项）、`gen-world`、`chunkgen`、
`structures`、`structure-rings`、`jigsaw templates` 全 0 不一致，`gen-world --through features
--break-self-test` 报 4 处证明比较器有效。产物在
`W:/data/bamboo-agents/reports/op-memprof-data/s6-profile/` 与 `s6-plain/`，明细表与推荐见
`docs/research/memory-profile-op-memprof.md`。

### 20.2 续：结构状态与群系表全进程共享（2026-11-22）

地物注册表共享之后，剩下按线程线性增长的常驻项是 `StructureThread` 里的
`WorldStructureState`（结构集、结构 / jigsaw 注册表、模板池、要塞环位置）和群系
`ParameterList`。两者构造完就只读，群系 R 树的 `lastResult` 本来就在线程本地（按「线程 +
表」索引），所以按 `(seed, settings, flat)` 在全进程缓存一份 `Arc`：首个线程用一条临时
`SeededRouter` 建好，其余线程直接克隆。建状态的输入与改动前每线程那份完全相同，要塞环
位置、群系吸附、结构放置都不变。

同口径重测（种子 20261121、视距 8）：归属表里 `biome climate search tree copy`
6.85 → 1.71 MB、`template pools and structure state` 15.74 → 10.56 MB（在线）/ 14.91 →
9.19 MB（离开后）；后者仍含每条线程 `SeededRouter::new` 编译密度函数的分配（按函数名
规则串进了这一类），真正共享的结构状态只占 0.98 MB。两项合计约 −10.9 MB 常驻，
`plain` 离开后工作集 157.3 → 145.0 MB、在线 216.6 → 212.4 MB（机器噪声 ±10–20 MB，
以归属表为准）。对拍 `structures`（9744 次选择比较）、`structure-rings`（864 次环 /
群系吸附）、`chunkgen --through features` 全 0 不一致。产物在
`W:/data/bamboo-agents/reports/op-memprof-data/s7-profile/` 与 `s7-plain/`。

### 20.3 续：`Worldgen` 只留启服后还会读的注册表（2026-11-22）

共享 `Worldgen` 是 24.93 MB 的常量项，其中最大的一块是 `raw: serde_json::Map`——解析时
把整份 `worldgen.json` 深拷了一份留着。逐个核对启服后还会调用 `Worldgen::raw()` 的地方
（`chunk::Generator::with_settings` 编译含水层 / 地表规则 / 雕刻器，`spawn::spawn_origin`
取出生点目标，`structure::pipeline` 建结构状态，游戏侧的 `processor_lists`），只有 10 张
顶层表会被读到：`noise_settings`、`density_function`、`material_rule`、`material_condition`、
`carver`、`biome_carvers`、`structure_set`、`structure`、`template_pool`、`processor_list`。
其余（`multi_noise_presets` 862 KB、`feature` 183 KB、`placed_feature` 117 KB、
`biome_features` 79 KB、`features_per_step`、`block_state_provider`、`end_biomes`、`noise`，
按紧凑 JSON 计约占 63%）在解析完成后就没人再读。

改动只在 `Worldgen::parse`：按 `RUNTIME_TABLES` 那 10 个键从顶层对象复制，其余丢弃；
`raw()` 的语义随之变成「启服后还会读的原始注册表」，新增单测 `raw_keeps_only_the_runtime_tables`
盯住键集合。**结果逐字节不变**，因为删掉的键没有任何读路径；`feature/flat.rs` 里那条测试
原来用 `data.raw()` 重解析一份 `Registry`，改为直接用 `Worldgen::features()`（少一次全量解析，
测试意图不变）。

实测（种子 20261121、视距 8，经机器级 heavy 锁串行）：同一 `startup` 快照里
`worldgen data: shared Worldgen` 24.93 → 11.50 MB（103248 块），**−13.43 MB 常驻**；不带
分析器的 release 服务端空载 / 在线 / 离开后 54.6 / 212.4 / 145.0 → 38.9 / 192.5 / 128.3 MB
（忙机器 ±10–20 MB，进程总量只作旁证，精确值以归属表为准）。对拍 `chunkgen --through
features`（886272 项）与 `structures`（9744 次选择比较）全 0 不一致，`cargo test -p
mc-bamboo-worldgen --lib` 355 passed。产物在
`W:/data/bamboo-agents/reports/op-memprof-data/s8-profile/` 与 `s8-plain/`。

`template_pool`（紧凑 481 KB）仍留在 `raw` 里，因为结构流水线每次建状态都要解析一份；
把它也改成进程级 `OnceLock` 就能再省约 2 MB，但会动结构状态的建法，本轮没做。

### 20.4 续：去掉重复全量解析，模板池进程级常驻（2026-11-22）

§20.3 把 `raw` 收到 10 张表之后，`chunk::parse_settings` 仍在**每条生成线程**建 `Generator`
时把整份 `worldgen.json`（4.4 MB）重新解析一遍，只为取一个几 KB 的 `noise_settings` 条目；
`feature::fossil::chain` 每次放置化石也会解析两遍；`feature::noise_state::holder_registry()`
没有调用者，却各自保留一条全量解析路径。现在：`parse_settings` 直接取 `Worldgen::raw()`
里的 `noise_settings[settings_id]`，`fossil::chain` 取 `raw` 里的 `processor_list`，
`holder_registry()` 删除（`Registry` 已持有同一张表）。数据同源，结果逐字节不变，新增单测
`chunk::tests::settings_match_a_fresh_full_parse` 把「取自 `raw`」与「重新解析整份文档」
逐项比较。

模板池同理：`template_pool` 只随数据版本变，和种子、世界类型、区块坐标无关。现在在
`Worldgen::parse` 里解析一次，存 `Worldgen::template_pools()`，`WorldStructureState.pools`
改为 `Arc<TemplatePools>`（同一份 `Arc` 跨线程 / 跨种子克隆），`RUNTIME_TABLES` 从 10 张
收到 9 张。因为 `TemplatePool::parse` 会预计算 `max_size`（官方懒算，这里提前算是为了保持
`Sync`，见 `pool.rs` 字段注释），模板外形会比改动前更早加载：空服多约 1.5 MB，有玩家时
本来就要加载，净效果仍是常驻减少。

实测（种子 20261121、视距 8、经 heavy 锁串行）：`startup` 快照 tracked live 13.5 → 11.9 MB，
`worldgen data: shared Worldgen` 11.50 → 8.41 MB（**−3.09 MB**，其中 `template_pool` 的
JSON 与逐状态解析被去掉，模板外形 +1.52 MB 提前到启服）。`startup` 峰值 41.4 MB（上一轮
33.0 MB，含提前加载的外形与机器波动）。对拍 `chunkgen --through features`（1 chunk /
1536 群系格 / 884736 方块 / 886272 项）与 `jigsaw pools`（2205 池 / 19994 件）全 0 不一致。

同一轮 `plain`（不带分析器）另量了「玩家离开后到底能回收多少」——假玩家 30 s、离开 20 s：
工作集 296.7 MB / 私有提交 283.7 MB；3 s 后 104.2 / 90.1 MB（默认 30 s 空闲释放清掉
128 MB 地形 + 64 MB 地物两份缓存）；随后外部调用 `EmptyWorkingSet`：工作集 2.2 MB，
私有提交仍是 90.1 MB——**只是换出页面，没有归还**。`run.sh` 的 `TRIM=1` 会做这个实验。
另一次把两份缓存上限减半（64 / 32 MB）的读数在线 303.0 MB，默认上限那次 332.2 MB，
但两次是不同运行、机器负载不同，只能当旁证；硬上限就是两份缓存的 MB 预算。

产物在 `W:/data/bamboo-agents/reports/op-memprof-data/s9-profile/`、`s9-plain2/`、
`s9-plain-halved/`。

### 20.5 续：sin 表与结构群系 R 树去重（2026-11-22）

§20.4 之后在线快照里最大的一项不再是 `Worldgen`，而是归属表上的「template pools and
structure state」9.43 MB。逐个分配点看，其中只有约 1.7 MB 是群系 R 树，其余是**每条计算
线程各编译一份**的密度函数 / 噪声采样器（`SeededRouter::new`，见 §3 的 #10）；另外
`mc_bamboo_core`、`carver`、`feature::ores`、`feature::dripstone_utils`、`mc-bamboo-loot`
各自建了一张 65536 项的 `Mth.sin` 表（各 256 KB）。

这一轮做两件小改动，结果逐字节不变：

- `Mth.sin` / `cos` 只保留 `mc_bamboo_core::mth` 那一张表，其余四处改成调用它。
  省 4 × 256 KB。
- `ParameterList` 的 `root` / `points` / `values` 改成 `Arc`，新增 `ParameterList::fork()`
  与 `MultiNoiseBiomeSource::fork()`：新实例共用 R 树和条目，只换一个 `lastResult` 槽的
  编号。`shared_structure` 里普通世界不再从条目重建一棵 R 树，而是 fork `Worldgen` 里的
  预置；平坦世界仍建自己的单点表。官方每份 `ParameterList` 的 `ThreadLocal lastResult`
  是独立的，槽必须分开，否则平局时上一次结果会改变搜索起点。

实测（`s10-profile`，种子 20261121、视距 8、经 heavy 锁）：同一 `online` 快照
「template pools and structure state」9.43 → **7.90–8.52 MB（−0.9 到 −1.5 MB）**，`climate::bucketize`
只剩 `Worldgen` 里的 1.66 MB，`shared_structure` 的 0.99 MB 也消失。`plain`（`s10-plain`）
读数：起服后空载 38.8 MB、一人在线 338.6 MB、离开后 20 s 106.9 MB（工作集；私有提交
22.9 / 324.0 / 95.2）。进程级差 2 MB 上下，落在忙机器的噪声里，以归属表为准。

对拍（都在 `structure-rings` / `structures` / `structure-validity` 官方代码上）：
`chunkgen --through features --seeds 1 --chunks 4` 3545088 项 0 不一致；
`structure-rings` 864 项、`structures` 9744 项选择 / 9280 项放置、`structure-validity`
2716 项，全 0 不一致。

**注意**：归属表把「因为调用栈里出现 `worldgen_structures::with_thread`」的分配都归到
「template pools and structure state」，所以剩下这 7.9 MB 的绝大部分其实是**每线程**
编译的密度函数（`density::*` 3.06、`noise::*` 1.53、`spline` 0.41、`Compiler::compile_node`
0.34……），不是模板池。之前把 #10 估成 0.23–1.16 MB 是按「generators」那一行读的，
偏小；真实收益约 6 MB，但拆共享只读程序与可变上下文仍要证明求值顺序不变，风险高。

产物在 `W:/data/bamboo-agents/reports/op-memprof-data/s10-profile/`、`s10-plain/`。

### 20.6 续：一份编译好的 `Generator` + 丢掉 `SeededRouter` 的重写记忆（2026-11-22）

§20.5 留下的 7.9 MB 主要是每条结构线程各编译一份的密度函数。这一轮先量清单个实例的
保留量（计数分配器、`Worldgen::shared()` 之后取差值，种子 20261121、`minecraft:overworld`）：

| 对象 | 建成后还活着的堆 |
|---|---:|
| 一个 `SeededRouter`（改动前） | **1,464,588 B（≈1.43 MB）** |
| 同上，清掉编译期重写记忆后 | **149,886 B（≈146 KB）** |
| 一个 `chunk::Generator`（`with_settings` 之后） | **242,766 B（≈237 KB）** |

两处浪费：

1. `Compiler::rewritten` / `keep_alive` 是 `DfRewriteRule.SLICE_UNIFORM_AXES` 的记忆，
   只在 `compile` 期间有用，`SeededRouter` 却把它一直留着，等于用地址把**整份密度函数图**
   钉在内存里。官方 `RandomState` 编译完也不留这份中间结果。
2. 每条计算线程都建一个 `Generator`，结构线程再多建一个同配置的；`ChunkMap` 在官方是
   一个 `RandomState` 给所有工作线程用。

改动：

- `Compiler::release_rewrites()` 清掉 `rewritten` / `keep_alive` / `caches`（并 `shrink_to_fit`）。
  `SeededRouter::new` 编译完八个路由采样器后立刻调用。`rewritten` 和 `keep_alive` 一起清，
  原始节点被释放后地址可能复用，但记忆已空，不会命中旧条目；`caches` 清掉后重新编译同一个
  `cache` 节点会取新编号，编号只要求在同一 `Context` 里自洽（`SeededRouter` 的上下文是
  `EMPTY_UNCACHED`，不用格子）。
- `Worldgen::shared_generator(settings_id, seed)`：全进程按 `(设置, 种子)` 缓存
  `Arc<chunk::Generator<'static>>`，地形线程（`with_generator` 的线程本地缓存改为存 `Arc`）
  和结构线程（`StructureThread.generator` 改为 `Arc`）共用同一份。平坦世界要先覆盖常数列，
  仍按线程各建一份，不进这张表。
- 为了让 `Generator` 能跨线程共享，`material::System` 里的 `bands_random: Random`
  （`Cell` 不可 `Sync`）挪到 `prepare` 的局部变量——它只在造陶土色带时用一次，各个
  `Random` 实例相互独立，取数顺序不变。

实测（`s11-profile`，`SETTLE=60 ONLINE=45 AFTER=25`，经 heavy 锁）：`left` 快照
「worldgen per thread: template pools and structure state」**7.84 → 1.54 MB**，
「worldgen per thread: generators」**1.16 → 0.00 MB（只剩 1 块）**，`shared Worldgen`
8.64 MB（s10 8.41，噪声内）。`startup` tracked live 11.9 MB（s10 的 `startup` 抓早了，
不可比）。`plain`（`s11-plain`）：起服后空载 38.9 / 一人在线 349.2 / 离开后 20 s 105.4 MB
（私有提交 22.9 / 332.4 / 90.7），和 s10 的 38.8 / 338.6 / 106.9 差在忙机器 ±10–20 MB 的
噪声里——本轮省下的约 7 MB 在进程级读数上看不出来，**以分配点实测和归属表为准**。

对拍：`chunkgen --through features --seeds 1 --chunks 4` 3545088 项、
`structures`（9280 放置 / 9744 选择）、`structure-rings`（864 项）全 0 不一致；
`cargo test -p mc-bamboo-worldgen --lib` 356 passed。新增单测
`compile_after_releasing_rewrites_matches_a_fresh_compiler`、
`shared_generator_is_one_per_settings_and_seed`、`threads_share_one_generator`。

产物在 `W:/data/bamboo-agents/reports/op-memprof-data/s11-profile/`、`s11-plain/`。

## 21. 三个维度的逐刻测量（D14，2026-12-02）

### 21.1 场景和采样口径

`dims-3` 使用普通地形和固定种子 20261116。服务端等每名假玩家完成初始落地，
再用传送把它放到目标维度。编号从 0 开始，按主世界、下界、末地顺序分组，
缺省人数是 `12,6,2`。客户端和服务端都可以用 `--dim-bots 20,0,0` 等三段人数
覆盖；客户端自动使用三段之和。客户端缺省以 4.3 格/秒在各自的高度向不同方向飞，
持续移动区块票。三处都允许自然刷怪。下界从基岩顶上方飞，末地从外岛区域起步。

`dims-portal` 使用新建的超平坦主世界。11 人在出生点附近游走，第 0 人站着。
服务端在游走范围外布置一座点亮的门，等 400 刻后把第 0 人送进门内。在途逻辑
按真门处理，下界由首次过门的票触发生成。客户端分别记收到入口定位包、收到下界
定位包、收到落脚区块包的时刻。最后一个就是这个假玩家发送 `player_loaded`
的时机。

机器为 Mac16,7（M4 Pro，14 逻辑核，48 GiB，macOS 27.2 26B123）。使用
release 构建，测量提交为 `29bbf4d1`。服务端和客户端各一个进程，视距 8，服务端数据纯内存。服务端使用
`--server-defaults`，缺省 7 条岛线程、7 条实体线程，Director 模式为 `thread`。串行档只将既有的
`BAMBOO_ISLANDS` 和 `BAMBOO_ISLAND_THREADS` 设为 0。其余负载和参数相同。
压测在共享机器上串着跑，未锁频或隔离其它进程。

`RUST_LOG=info,bamboo_bench=debug` 在压测钩子下启用逐刻样本。主刻总耗时从刻开始
计到剖析报告输出前。并行的主控耗时沿用 `master_busy` 口径，从同一时刻的总耗时
扣掉在等岛的时间。串行从总耗时扣除各维度的区块准备、光照、岛的时钟、世界段和
玩家段。主控占比为 `sum(主控耗时) / sum(主刻耗时)`。并行岛耗时为工作线程开跑至
交回的时间，按实际完成的岛刻计，包括补刻。回收发生在哪个主刻，该样本就归入
哪个主刻。串行每维度每主刻一条样本。百分位用原始纳秒样本排序，取最近秩，
再换算成毫秒。主控可与岛并行推进宿主，因此岛耗时与主控耗时的和可以超过主刻。

### 21.2 命令

在工作树根目录构建并串行执行各轮。每次启动全新世界。下面的函数为服务器保留独立日志，
并用 SIGINT 正常关服。端口和目录对应本次结果。

```bash
cargo build --release -p mc-bamboo-loadtest

bin="$PWD/target/release/bamboo-loadtest"
out="$PWD/target/agent-tmp/dimensions"
mkdir -p "$out"
export RUST_LOG=info,bamboo_bench=debug NO_COLOR=1

run_dims() {
    local name=$1 port=$2 scene=$3 duration=$4
    shift 4
    local dir="$out/$name" addr="127.0.0.1:$port" timer server
    mkdir -p "$dir"
    BAMBOO_PROFILE=10 /usr/bin/time -l "$bin" serve --addr "$addr" --scenario "$scene" \
        --server-defaults --director-mode thread "$@" > "$dir/server.log" 2>&1 &
    timer=$!
    until rg -q 'bench scenario ready' "$dir/server.log"; do
        kill -0 "$timer" || return 1
        sleep 0.2
    done
    "$bin" --addr "$addr" --scenario "$scene" --duration "$duration" \
        --ramp 3 "$@" --json "$dir/client.json" > "$dir/client.log" 2>&1
    server=$(pgrep -P "$timer" -x bamboo-loadtest)
    kill -INT "$server"
    wait "$timer"
}

unset BAMBOO_ISLANDS BAMBOO_ISLAND_THREADS
run_dims dims-parallel 33417 dims-3 95
BAMBOO_ISLANDS=0 BAMBOO_ISLAND_THREADS=0 run_dims dims-serial 33418 dims-3 95
run_dims overworld-parallel 33419 dims-3 95 --dim-bots 20,0,0
BAMBOO_ISLANDS=0 BAMBOO_ISLAND_THREADS=0 run_dims overworld-serial 33420 dims-3 95 --dim-bots 20,0,0
run_dims portal-cold 33421 dims-portal 75
BAMBOO_ISLANDS=0 BAMBOO_ISLAND_THREADS=0 run_dims calibration-serial 33422 dims-3 80 --dim-bots 36,24,20 --speed 8.6
run_dims calibration-parallel 33423 dims-3 80 --dim-bots 36,24,20 --speed 8.6

summary=tools/mc-bamboo-loadtest/summarize-dimensions.py
for name in dims-parallel dims-serial overworld-parallel overworld-serial; do
    python3 "$summary" "$out/$name/server.log" "$out/$name/client.log" --start 45 --end 85
done
python3 "$summary" "$out/portal-cold/server.log" "$out/portal-cold/client.log" --portal
for name in calibration-serial calibration-parallel; do
    python3 "$summary" "$out/$name/server.log" "$out/$name/client.log" --start 30 --end 70
    python3 "$summary" "$out/$name/server.log" "$out/$name/client.log" --start 70 --end 78
done
```

### 21.3 三维度与主世界对照

四轮共用客户端启动后第 45–85 秒的采样窗口。下表的整刻、主控和岛耗时均为 ms。
三维度两轮各有 `connected=20 login_failures=0 dropped=0`，客户端都记录了 6 次进入下界、
2 次进入末地的定位。缺省档最后一份完整剖析中三个岛分别有 12、6、2 名玩家，加载着
2970、1897、1117 个区块，实体为 1299、350、88。

| 场景 | 调度 | 刻数 | 整刻均值 | p50 | p95 | p99 | max | > 50 ms | 主控均值 | 主控占比 | 峰值 RSS（字节） |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 12 / 6 / 2 | 缺省 | 800 | 15.558385 | 13.863458 | 27.830542 | 43.841708 | 66.782541 | 4 | 0.558288 | 3.588344% | 1920696320 |
| 12 / 6 / 2 | 串行 | 798 | 19.297064 | 18.518709 | 27.567917 | 45.139500 | 78.998291 | 5 | 0.368174 | 1.907925% | 1703968768 |
| 20 / 0 / 0 | 缺省 | 799 | 20.578747 | 19.227583 | 34.139833 | 48.548625 | 54.174000 | 2 | 2.185330 | 10.619354% | 1615659008 |
| 20 / 0 / 0 | 串行 | 800 | 19.981233 | 18.560875 | 32.281000 | 45.336041 | 87.917541 | 5 | 2.139430 | 10.707199% | 1632567296 |

| 场景 | 调度 | 维度 | 样本 | 岛均值 | p50 | p95 | p99 | max |
|---|---|---|---:|---:|---:|---:|---:|---:|
| 12 / 6 / 2 | 缺省 | 主世界 | 800 | 13.614210 | 12.723958 | 20.251333 | 26.637084 | 68.428834 |
| | | 下界 | 800 | 7.887555 | 6.865833 | 13.388417 | 20.600958 | 41.967375 |
| | | 末地 | 800 | 2.567656 | 1.626458 | 7.412875 | 11.624833 | 19.098958 |
| 12 / 6 / 2 | 串行 | 主世界 | 798 | 11.955473 | 11.492417 | 16.889917 | 27.704917 | 62.087875 |
| | | 下界 | 798 | 5.760478 | 5.469835 | 8.461167 | 12.848874 | 20.796541 |
| | | 末地 | 798 | 1.212939 | 1.105125 | 1.806501 | 3.707626 | 10.475417 |
| 20 / 0 / 0 | 缺省 | 主世界 | 799 | 18.018928 | 17.955834 | 24.247958 | 30.471667 | 48.660583 |
| 20 / 0 / 0 | 串行 | 主世界 | 800 | 17.841802 | 17.772458 | 22.381834 | 27.382209 | 42.437541 |

20 人都在主世界时，两档整轮日志只有主世界岛，下界和末地各为 `n=0`。从启动到关服没
有其它维度的岛样本。无票时宿主也懒建，第一次挂票才创建宿主和相应的岛。已建过的岛
在空下来后拆除，由 `an_emptied_nether_island_is_dropped` 测试覆盖。此证据针对派岛开销，
两个维度仍各自更新边界与 `emptyTime`。


在合入上游修正后的 `bd698318` 上，用已有的内联微基准额外比较两种空维度状态。
一名主世界玩家，另两个宿主分别保持懒建状态或预建后留空，每档 2000 刻 × 5 轮。
宿主预建的 p50 差值是 +0.50 µs。轮次输出的均值差值为 −7.70 µs，和 p50 差值
方向相反，单次对照不足以判定均值变快。

```bash
cargo test --release -p mc-bamboo-game --lib empty_dimension_overhead -- --ignored --nocapture --test-threads 1
```

```text
empty dimension overhead over 2000 ticks x 5 rounds: overworld alone p50 11.62 us mean 21.87 us; with empty nether and end hosts p50 12.12 us mean 14.18 us; difference p50 +0.50 us mean -7.70 us
```

主世界 20 人一轮的后段出现主控耗时尖刺。缺省档在客户端约第 70–80 秒的剖析报告中，
`master_busy` max 为 36.575 ms，`inbox` max 为 36.390 ms，同期 `ticket_update` max
为 0.209 ms、`flush` max 为 0.931 ms。尖刺集中在收包阶段，空的下界和末地没有派岛。
样本能定位到阶段，收包阶段内部原因仍待细分。

### 21.4 第一次过门

`entry_tick=416 position_ns=350699708 center_ns=404080750 after_respawn_ns=53421708 center=-1,-1`。
从入口定位包到下界定位包等待 350.699708 ms，到收到落脚区块共 404.080750 ms。
下界在第 419 刻第一次有岛样本，入口之前下界样本为 0。其余 11 人留在主世界。

| 窗口 | 刻号 | 刻数 | 整刻 p50 / p95 / p99 / max（ms） | 主世界岛 p50 / p95 / p99 / max（ms） | 整刻 > 50 ms |
|---|---|---:|---|---|---:|
| 过门前 | 316–415 | 100 | 1.659041 / 1.964292 / 2.084750 / 2.484916 | 1.449875 / 1.689708 / 1.819833 / 2.247125 | 0 |
| 等下界位置 | 416–423 | 8 | 2.424916 / 4.439541 / 4.439541 / 4.439541 | 1.828208 / 2.178292 / 2.178292 / 2.178292 | 0 |
| 等落脚区块 | 424 | 1 | 2.049500 / 2.049500 / 2.049500 / 2.049500 | 1.774250 / 1.774250 / 1.774250 / 1.774250 | 0 |
| 落地后 5 秒 | 425–524 | 100 | 2.125083 / 3.546625 / 7.403125 / 8.180500 | 1.861959 / 3.026834 / 5.971542 / 6.393792 | 0 |

第 423 刻交付下界位置，整刻 4.439541 ms、主控 2.600457 ms。等待期间主世界岛的最大值
为 2.178292 ms，低于前 100 刻的 2.247125 ms。落地后继续交付区块的 100 刻中，
主世界出现了 6.393792 ms 的岛耗时，仍在 50 ms 预算内。这是一趟冷门、一个种子的结果。


### 21.5 重负载校准与设计估算

设计稿的刷怪塔场景没有给出塔的布局或实体数量。用 36 / 24 / 20 人、8.6 格/秒的
新地形探索尝试逼近三个岛的目标耗时。两档各有 `connected=80 login_failures=0 dropped=0`。
30–70 秒窗口覆盖负载逐步升高的过程，70–78 秒窗口看进服约一分钟后的负载。
岛列为各维度忙时的样本均值，单位均为 ms，岛顺序为主世界 / 下界 / 末地。

| 调度 | 客户端时间 | 刻数 | 整刻均值 | 整刻 p50 / p95 / p99 | > 50 ms | 三维度岛均值 | 主控均值 | 主控占比 |
|---|---|---:|---:|---|---:|---|---:|---:|
| 串行 | 30–70 s | 704 | 44.371713 | 34.106958 / 96.979416 / 119.190500 | 218 | 19.815612 / 13.885373 / 6.973963 | 3.696765 | 8.331356% |
| 缺省 | 30–70 s | 800 | 23.350421 | 21.654542 / 39.510083 / 51.405041 | 10 | 18.249295 / 13.085830 / 7.504851 | 3.447321 | 14.763419% |
| 串行 | 70–78 s | 115 | 66.609485 | 65.666625 / 111.963708 / 119.368709 | 84 | 23.414309 / 20.879676 / 9.655118 | 12.660381 | 19.006875% |
| 缺省 | 70–78 s | 159 | 24.674385 | 23.444875 / 36.908250 / 42.642292 | 0 | 16.759771 / 13.238485 / 6.308130 | 7.855049 | 31.834831% |

| 设计稿 3.6 的场景 | 串行估算 → 实测 | 并行估算 → 实测 | 差异 |
|---|---|---|---|
| 20 人全在主世界 | 25–50 → 18.560875 ms | 25–50 → 19.227583 ms | p50 都低于估算。这轮飞行速度是 4.3 格/秒，[历史基准第 39.1 节](performance-optimizations.md)使用 33 格/秒，实体执行配置和采样窗口也有差异。 |
| 12 / 6 / 2 | 25–50 → 18.518709 ms | 15–30 → 13.863458 ms | p50 加速 1.34 倍，均值加速 1.24 倍，低于估算的 1.4–1.7 倍。p95 从 27.567917 ms 到 27.830542 ms，尾部无同等幅度的收益。 |
| 主世界 30 ms + 下界刷怪塔 25 ms + 末地 15 ms | 70 → 66.609485 ms | 30 → 24.674385 ms | 采用 80 人场景第 70–78 秒的整刻均值作近似。串行的三个岛均值比目标分别少约 7、4、5 ms，主控均值另占 12.660381 ms。两档的岛耗时也有差距，无法把全部差值归给调度。 |
| 只有主世界有人，另两个维度空着 | 基准 → 下界、末地各派岛 0 次 | 基准 + 0.04–0.08 ms（取消派空岛后约 0）→ 下界、末地各派岛 0 次 | 实测核对了取消空岛后的派发次数。两档实测均值见 21.3，开销未与改多维度前的提交作差。 |

12 / 6 / 2 组的主控均值小于 1 ms，符合设计稿的量级。全主世界组的主控均值超过
2 ms，80 人后段两档分别升到 12.660381 和 7.855049 ms。估算里的固定主控耗时
不足以描述更重的探索负载。过门这项的实测等待 404.080750 ms 落在设计稿的
「几百毫秒」量级，等待期间其余玩家仍由主世界岛持续推进。

## 22. 区块装卸的村庄 POI 距离：局部维护前后（fly-20，2026-12-04）

性能复查（`.deps/reviews/perf-review-1203.md` 第二节）发现 fly-20 的 `deliver_storage` 和
`reclaim_tables` 大部分花在 POI 表上：每交接一列都整表重数村庄源段、BFS 重算整张村庄距离表。
改法和正确性证据见 [`performance-optimizations.md` 第 45 节](performance-optimizations.md)；
这里只记整服的交替对照。

改前 A（main `0e51c93b4`）和改后 B 两个 release 二进制交替跑，每轮新开同种子平坦世界（服务端
纯内存），同一端口，先停上一个再起下一个；服务端 `BAMBOO_PROFILE=5`，客户端 20 名飞行假玩家
（33 格/秒，分散）42 秒、3 秒爬坡。只取完全落在客户端第 [10, 41) 秒里的 5 秒报告；均值按样本数
加权，p99 取各份报告 p99 的中位数；客户端区块包是同一窗口每秒收到的合计。

```bash
CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release -p mc-bamboo-loadtest   # 两个版本各拷一份
BAMBOO_PROFILE=5 BAMBOO_PROFILE_ISLANDS=1 bamboo-loadtest-<A|B> serve --addr 127.0.0.1:34970 \
    --view-distance 8 --max-players 500 --server-defaults --director-mode thread --chunk-worker-threads 8
bamboo-loadtest-<A|B> --addr 127.0.0.1:34970 --bots 20 --pattern fly --layout spread --ramp 3 \
    --duration 42 --json client.json
```

| 次序 | 整刻 mean / p99 | 主控 `master_busy` mean / p99 | 岛忙 mean / p99 | 安装柱 `deliver_storage` mean / p99 | 收柱各表 `reclaim_tables` mean / p99 | 交 / 收柱每刻 | 客户端收区块包/s | 1 分钟负载 |
|---|---|---|---|---|---|---|---|---|
| A1 | 25.98 / 130.02 | 22.79 / 125.83 | 2.13 / 8.65 | 9.98 / 83.89 | 3.59 / 0.08 | 5.99 / 4.81 | 55.5 | 85–122 |
| B1 | 17.01 / 83.89 | 8.99 / 29.36 | 8.59 / 16.78 | 0.20 / 2.36 | 0.03 / 0.16 | 4.29 / 6.96 | 107.6 | 97–106 |
| A2 | 35.29 / 184.55 | 31.91 / 184.55 | 2.24 / 9.44 | 14.52 / 54.53 | 8.85 / 67.11 | 6.96 / 7.49 | 96.6 | 85–97 |
| B2 | 12.43 / 16.78 | 4.52 / 6.82 | 8.89 / 8.39 | 0.14 / 0.46 | 0.05 / 0.23 | 12.21 / 8.12 | 336.1 | 64–81 |

单位 ms（区块数、包数除外）。四轮客户端都是 20 连 20、掉线 0，客户端和服务端都正常退出；每轮 5–6 份
完整报告。机器同时有另外 5 个代理在编译和测试，1 分钟负载 64–122，所以只看同一时段里交替的相对值。

- 两对的安装柱从 9.98 / 14.52 ms 降到 0.20 / 0.14 ms，收柱各表从 3.59 / 8.85 ms 降到
  0.03 / 0.05 ms；主控少了 60.6% / 85.8%，整刻少了 34.5% / 64.8%。
- 客户端收到区块包的速率是改前的 1.9 / 3.5 倍。改前主控卡在 POI 上，岛反而闲（2.1–2.2 ms）；
  改后交付的区块多了，岛忙升到 8.6–8.9 ms，这是多干活，不是变慢。
- 改后主控剩下的 4.5–9 ms 主要是 `ticket_update`（约 4.9 ms）和 `director_events`（约 2.5 ms），
  和 POI 无关。
- p99 是各份报告 p99 的中位数，尖峰集中在一两份报告里时会比均值还小（如 A1 的收柱各表）。

世界里实时的占用源数没有单独记，降幅不能推广到每个存档；不依赖负载的证据是第 45.3 节的固定工作量
探针。

## 23. 刷怪候选区间合并与属性同步免分配的测量（2026-12-04，分支 `perf-spawn-attrs`）

改动和逐位一致的证据见 [performance-optimizations.md 第 46 节](performance-optimizations.md)。
这一节只记命令和原始数字。同机另有 5 个代理在编译和测试，1 分钟负载 15–140；所有对照都是
同一时间段里交替跑的，跨行、跨小节不要相减。

### 23.1 命令

两个微基准都把改动之前的实现原样留在测试参照里（`natural_spawn/reference.rs`、
`player_attributes/reference.rs`），在同一个进程里和现在的实现交替（A/B/A/B），先比结果再计时：

```bash
CARGO_PROFILE_RELEASE_DEBUG=0 cargo test --release -p mc-bamboo-game --lib --no-run
# 刷怪候选：37×37 全加载、区块等级全开；RUNS_BENCH_PLAYERS / RUNS_BENCH_SPREADS / RUNS_BENCH_CALLS 可改
<测试二进制> spawning_runs_against_layouts --ignored --nocapture --test-threads 1
# 属性同步：ATTR_BENCH_PLAYERS（缺省 80）/ ATTR_BENCH_CALLS（缺省 150）
<测试二进制> attribute_sync_steady_state --ignored --nocapture --test-threads 1
```

整服 wander-80：改前（main `0e51c93b4`）和改后各编一个压测二进制，每次起一个服务端、跑 42 秒
客户端、发 SIGINT 停服，下一次换另一个二进制，同一端口：

```bash
CARGO_PROFILE_RELEASE_DEBUG=0 cargo build --release -p mc-bamboo-loadtest   # 两个版本各拷一份
BAMBOO_PROFILE=5 BAMBOO_PROFILE_ISLANDS=1 RUST_LOG=info \
    /usr/bin/time -l bamboo-loadtest serve --addr 127.0.0.1:35001 --view-distance 8 \
    --max-players 500 --server-defaults --director-mode thread --chunk-worker-threads 8
bamboo-loadtest --addr 127.0.0.1:35001 --bots 80 --pattern wander --layout cluster \
    --ramp 3 --duration 42 --json client.json
```

阶段耗时只取客户端开始 10 秒后、结束前 1 秒内完整的 5 秒报告，按样本数加权平均。
`/usr/bin/time -l` 的指令数、周期数是整个服务端进程的（含开服和关服），第一组没有套它。
每次都是 80 人连上、0 掉线、0 登录失败，服务端退出码 0。

### 23.2 微基准

刷怪候选（µs/次，A 老写法、B 新写法；「每刻」老写法收集两次、新写法一次）：

| 时间 / 负载 | 玩家 | 跨度 | 唯一候选 | 单次 A1 → B1 / A2 → B2 | 每刻 A1 → B1 / A2 → B2 |
|---|---:|---:|---:|---|---|
| 10:44 / 77 | 1 | 24 | 200 | 1.475 → 0.914 / 1.463 → 0.912 | 2.963 → 0.910 / 2.897 → 0.915 |
| 10:44 / 77 | 1 | 800 | 191 | 1.441 → 0.931 / 1.448 → 0.932 | 2.882 → 0.929 / 2.910 → 0.935 |
| 10:44 / 77 | 2 | 24 | 216 | 5.341 → 1.151 / 5.348 → 1.145 | 10.741 → 1.149 / 10.762 → 1.155 |
| 10:44 / 77 | 2 | 800 | 191 | 1.453 → 0.936 / 1.442 → 0.936 | 2.889 → 0.937 / 2.877 → 0.938 |
| 10:44 / 77 | 80 | 24 | 588 | 138.340 → 16.704 / 139.299 → 16.786 | 298.551 → 16.816 / 368.265 → 16.272 |
| 10:44 / 77 | 80 | 200 | 779 | 151.624 → 17.382 / 161.886 → 17.526 | 423.269 → 47.577 / 752.418 → 17.622 |
| 10:44 / 77 | 80 | 800 | 1208 | 118.273 → 75.617 / 167.720 → 25.695 | 332.018 → 25.059 / 236.958 → 25.538 |
| 11:16 / 83 | 1 | 24 | 200 | 1.358 → 0.847 / 1.351 → 0.844 | 2.714 → 0.844 / 2.712 → 0.843 |
| 11:16 / 83 | 1 | 200 | 163 | 1.290 → 0.817 / 1.302 → 0.816 | 2.563 → 0.814 / 2.573 → 0.807 |
| 11:16 / 83 | 1 | 800 | 191 | 1.366 → 0.875 / 1.377 → 0.873 | 2.685 → 0.872 / 2.684 → 0.870 |
| 11:16 / 83 | 2 | 24 | 216 | 4.973 → 1.072 / 4.968 → 1.078 | 10.006 → 1.089 / 10.042 → 1.080 |
| 11:16 / 83 | 2 | 200 | 363 | 4.408 → 1.720 / 4.410 → 1.724 | 8.833 → 1.720 / 8.857 → 1.716 |
| 11:16 / 83 | 2 | 800 | 334 | 4.185 → 1.666 / 4.180 → 1.664 | 8.374 → 1.664 / 8.376 → 1.677 |
| 11:16 / 83 | 80 | 24 | 588 | 129.859 → 26.676 / 138.460 → 15.625 | 294.410 → 15.539 / 339.851 → 15.141 |
| 11:16 / 83 | 80 | 200 | 779 | 149.542 → 16.500 / 334.019 → 16.816 | 797.841 → 177.001 / 711.239 → 16.819 |
| 11:16 / 83 | 80 | 800 | 1208 | 113.602 → 23.646 / 112.988 → 23.630 | 718.547 → 23.933 / 224.149 → 23.669 |

10:44 那一轮一两个人时把旁观者也算进去了，「跨度 200」两行落在只有旁观者的布局上、全是空跑，
没列；之后基准改成一两个人时全用生存模式（11:16 那轮）。两轮的 2 人「跨度 800」唯一候选不同
（191 / 334）也是这个原因。

属性同步（80 名创造模式玩家人人互见，150 次调用）：

| 时间 / 负载 | A 老写法 | B 现在 |
|---|---|---|
| 10:44 / 74 | 119.226 / 119.357 µs，721.0 次分配/次 | 54.843 / 57.610 µs，0.0 次分配/次 |
| 11:16 / 83 | 119.381 / 114.717 µs，721.0 次分配/次 | 55.542 / 56.121 µs，0.0 次分配/次 |

### 23.3 wander-80 整服

每行一次运行，按运行先后排。阶段列依次是整刻 / `random_ticks` / `entity_sync_and_tracking` /
岛忙 / 主控忙的均值（ms）。

| 组 | 版本 | 次序 | 1 分钟负载（前–后） | 整刻 / 随机刻等 / 追踪同步 / 岛忙 / 主控 | 进程指令数（G） | 进程周期数（G） |
|---|---|---:|---|---|---:|---:|
| 一 | A 改前 | 1 | 47–27 | 3.210 / 1.258 / 0.674 / 2.834 / 0.234 | — | — |
| 一 | B 改后 | 2 | 27–20 | 3.561 / 1.083 / 0.685 / 2.906 / 0.272 | — | — |
| 一 | A 改前 | 3 | 20–15 | 3.996 / 1.385 / 0.785 / 3.313 / 0.274 | — | — |
| 一 | B 改后 | 4 | 15–34 | 7.348 / 1.876 / 1.177 / 5.681 / 0.384 | — | — |
| 一 | A 改前 | 5 | 34–40 | 7.723 / 2.420 / 1.325 / 6.281 / 0.398 | — | — |
| 一 | B 改后 | 6 | 40–49 | 8.340 / 2.057 / 1.420 / 6.696 / 0.386 | — | — |
| 二 | A 改前 | 1 | 62–73 | 9.820 / 2.777 / 1.487 / 7.569 / 0.372 | 130.69 | 46.79 |
| 二 | B 改后 | 2 | 73–90 | 8.401 / 1.751 / 1.237 / 5.900 / 0.402 | 122.18 | 44.93 |
| 二 | B 改后 | 3 | 90–83 | 7.157 / 1.680 / 1.083 / 5.298 / 0.399 | 122.46 | 46.06 |
| 二 | A 改前 | 4 | 83–104 | 13.874 / 3.042 / 1.557 / 9.205 / 0.508 | 129.37 | 47.27 |
| 二 | A 改前 | 5 | 117–132 | 13.842 / 2.794 / 1.601 / 9.135 / 0.534 | 128.07 | 44.16 |
| 二 | B 改后 | 6 | 129–129 | 11.012 / 1.930 / 1.198 / 7.405 / 0.482 | 120.79 | 42.39 |
| 二 | B 改后 | 7 | 129–140 | 9.582 / 1.687 / 1.082 / 6.077 / 0.512 | 121.32 | 42.02 |
| 二 | A 改前 | 8 | 140–107 | 6.535 / 1.866 / 0.988 / 5.009 / 0.353 | 130.96 | 47.36 |

第二组的进程指令数四轮全低于改前四轮（均值 129.77 → 121.69 G，−6.2%；每次约 805 刻，约每刻
少 1000 万条），周期数均值 46.40 → 43.85 G。第一组负载低一些，但阶段耗时同样跟着负载漂移，
A/B 之间的差别落在噪声里。

## 24. 生物热路径的测量（2026-12-04，分支 `perf-mobs`）

改动和一致性证据见 [performance-optimizations.md 第 47 节](performance-optimizations.md)。
这一节只记命令和原始数字。同机另有 5 个代理在编译和测试，1 分钟负载 20–115；所有对照都是
同一时间段里交替跑的，跨行、跨小节不要相减。

### 24.1 命令

每个版本先编一个 release 测试二进制、拷进工作树的 `target/agent-tmp/base/`，再交替运行：

```bash
cargo test --release -p mc-bamboo-blocks --lib --no-run    # 每个版本各拷一份 deps/mc_bamboo_blocks-*
# 生物压测（生产缺省口径：碰撞上限 8、降频开、独立寻路阶段缺省预算）
MOB_STRESS_SCENE=tower-1x1 MOB_STRESS_THREADS=7 MOB_STRESS_WARM=50 MOB_STRESS_MEASURE=100 \
    MOB_STRESS_MAX_COLLISIONS=8 MOB_STRESS_THROTTLE=1 MOB_STRESS_PATHFINDING=0 \
    <二进制> entity::mob::timing::stress::mob_stress --ignored --nocapture --exact
# 寻路单线程微基准（PATH_BENCH_ROUNDS 缺省 15）
<二进制> entity::mob::path::tests::path_search_bench --ignored --nocapture --exact
# 发布阶段：3000 掉落物 + 300 下落方块
STRESS_TICKS=50 STRESS_THREADS=1,8 \
    <二进制> entity::parallel::tests::stress_reports_compute_apply_and_clone_costs --ignored --nocapture --exact
# 密集掉落物合并
<二进制> entity::parallel::tests::item_merge_density_stress --ignored --nocapture --exact
```

采样用 `/usr/bin/sample <pid> 6 1`，长跑时把 `MOB_STRESS_MEASURE` / `STRESS_TICKS` 加大。
版本：`blocks-fix` = 夹具修正 `1985d0e57`（原实现），`blocks-step1` = 寻路 `f12a6a8d0`，
`blocks-push2` = 加范围查询、发布迭代器、合并借读，`blocks-push3` = 再加 `RowBox` 和旧行原地处理。

### 24.2 寻路

夹具修正前后（`blocks-base` 原夹具 → `blocks-fix`，同一份寻路代码，`chase-obstacles`，负载约 70）：
寻路累计 8.835 / 10.112 → 1.908 / 1.839 ms / 刻，请求 5.9 / 刻、展开 533.3 / 刻、成功 5.9 / 刻两边相同。

修正后改前 A（`blocks-fix`）对第一版按格缓存 B（`blocks-path1`，还没有整段免扫），`chase-obstacles`，
负载约 20：寻路累计 0.877–0.968 → 0.366–0.446 ms / 刻，计数相同。同一场景负载 40–49 时三个版本
交替（A / 按格缓存 / 加整段免扫）各三轮，寻路累计 0.909 / 1.082 / 1.559、1.003 / 0.972 / 0.809、
0.824 / 0.800 / 0.437 ms / 刻，p50 在同一版本内就从 0.75 跳到 1.89，分不出后两版，所以另写了
单线程微基准。

采样（修正后、改前，`chase-obstacles` 长跑 6 秒）：`find_path_with_nodes` 之内 `Search::state`
自身 38.4%，`getPathTypeOfMob` 的缓存闭包 10.6%，`state_path_type` 6.3%。

单线程微基准 `path_search_bench`，`bench-old`（改前的 `path.rs`）和 `bench-new` 交替三遍，
`PATH_BENCH_ROUNDS=15`（ms）：

| 次序 | 版本 | 负载 | mixed 最小 / 中位 | chase 最小 / 中位 |
|---:|---|---|---|---|
| 1 | 改前 | 42.33 | 358.496 / 367.680 | 101.600 / 154.029 |
| 2 | 改后 | 40.83 | 76.575 / 127.253 | 7.906 / 8.188 |
| 3 | 改前 | 41.96 | 372.314 / 827.534 | 86.476 / 133.835 |
| 4 | 改后 | 45.00 | 79.564 / 140.952 | 7.970 / 12.191 |
| 5 | 改前 | 46.28 | 479.984 / 664.240 | 70.335 / 115.839 |
| 6 | 改后 | 48.63 | 78.968 / 88.074 | 7.965 / 8.287 |

两边每次都是 mixed 展开 37297、摘要 `e8333b08a282cdcb`，chase 展开 12792、摘要 `717014beab870eb9`。

### 24.3 推挤（`tower-1x1`）

350 只牛，7 线程，`MOB_STRESS_WARM=50 MOB_STRESS_MEASURE=100`，3 轮交替；「推挤」是各线程推挤
耗时之和，「算」是框架的 compute 墙钟（ms / 刻）。每次推挤命令都是 2800.0 / 刻，寻路请求 1.4 / 刻。

| 组 | 版本 | 负载 | 实体刻 p50 / p95 / p99 | 推挤 | 算 |
|---|---|---|---|---|---|
| 一 | A `blocks-step1` | 54.83 | 0.752 / 0.802 / 0.813 | 1.816 | 0.520 |
| 一 | B 第一版（整表排序没停） | 51.40 | 0.681 / 0.743 / 0.846 | 1.499 | 0.464 |
| 一 | A | 51.40 | 0.727 / 0.778 / 0.815 | 1.778 | 0.501 |
| 一 | B | 51.40 | 0.682 / 0.747 / 0.798 | 1.555 | 0.471 |
| 一 | A | 51.40 | 0.747 / 0.813 / 0.843 | 1.805 | 0.506 |
| 一 | B | 51.40 | 0.690 / 0.799 / 1.639 | 1.545 | 0.473 |
| 二 | A `blocks-step1` | 63.37 | 0.758 / 0.862 / 1.201 | 1.856 | 0.533 |
| 二 | B `blocks-push2` | 63.37 | 0.709 / 0.807 / 0.884 | 1.273 | 0.479 |
| 二 | A | 59.50 | 0.791 / 1.305 / 2.181 | 2.044 | 0.583 |
| 二 | B | 59.50 | 0.602 / 0.674 / 0.730 | 1.025 | 0.379 |
| 二 | A | 59.50 | 0.964 / 1.240 / 1.332 | 2.408 | 0.729 |
| 二 | B | 59.50 | 1.063 / 1.934 / 5.291 | 1.249 | 0.740 |
| 三 | A `blocks-step1` | 105.78 | 2.858 / 6.726 / 43.328 | 4.310 | 2.760 |
| 三 | B `blocks-push3` | 104.84 | 1.822 / 7.313 / 49.937 | 1.668 | 1.796 |
| 三 | A | 104.84 | 2.578 / 4.747 / 38.101 | 4.331 | 2.327 |
| 三 | B | 109.90 | 2.159 / 6.945 / 76.397 | 1.825 | 2.258 |
| 三 | A | 109.90 | 2.694 / 9.933 / 53.723 | 4.152 | 2.572 |
| 三 | B | 109.90 | 2.408 / 10.368 / 56.802 | 2.305 | 2.700 |

第一组之后采样（`blocks-push1` 长跑）：算阶段里 `Shared::for_each_in` 的筛选闭包自身 17.9%，
`sort_unstable_by_key` 的快排 + 小排序 + 取中位共 15.6%，全部来自 `pushable_others`——第一批
够数以后仍把剩下的候选整表排了序。修掉、再加 `RowBox` 之后是第二、三组。第三组负载过百，
p95 / p99 主要是同机调度抖动。

### 24.4 发布阶段（`stress_reports_compute_apply_and_clone_costs`）

3000 掉落物 + 300 下落方块，`STRESS_TICKS=50`，每格是 50 刻累计（ms），「发布」= 发布 + 寻路阶段 +
`begin_entity_tick`。

第一组（负载 45–47），A `blocks-step1`、B `blocks-push2`（边取边发布、丢弃实体稀疏，还没有原地处理）：

| 次序 | 版本 | 线程 | 总 | 复制 | 算 | 发布 | 落地 |
|---:|---|---:|---|---|---|---|---|
| 1 | A | 1 | 166.616 | 3.298 | 132.472 | 26.678 | 4.156 |
| 1 | A | 8 | 161.444 | 7.558 | 92.727 | 53.831 | 7.293 |
| 2 | B | 1 | 138.312 | 3.195 | 113.910 | 18.500 | 2.690 |
| 2 | B | 8 | 62.208 | 2.966 | 37.575 | 19.122 | 2.535 |
| 3 | A | 1 | 145.700 | 3.171 | 114.927 | 24.745 | 2.844 |
| 3 | A | 8 | 67.518 | 2.951 | 37.294 | 24.591 | 2.675 |
| 4 | B | 1 | 139.492 | 3.016 | 115.586 | 18.207 | 2.672 |
| 4 | B | 8 | 64.625 | 3.219 | 37.269 | 19.872 | 4.256 |
| 5 | A | 1 | 186.394 | 4.128 | 147.988 | 30.551 | 3.708 |
| 5 | A | 8 | 112.750 | 4.822 | 66.830 | 35.628 | 5.450 |
| 6 | B | 1 | 142.090 | 3.067 | 118.312 | 18.232 | 2.470 |
| 6 | B | 8 | 85.586 | 3.264 | 54.848 | 23.618 | 3.846 |

`blocks-push2` 长跑采样（8 线程 6 秒）：`commit_timed` 之内 `_platform_memmove` 32.9%（其中 264 / 334 个
样本在 `EntityStore::publish_entity` 里），`publish_entity` 自身 24.9%，`Entity::split_reusing` 15.2%，
取结果的迭代器 6.5%，`RowResult` 析构 5.6%。据此做了旧行原地处理、免查 `index`（`blocks-push3`）。

第二组（负载 110–113），A `blocks-step1`、B `blocks-push2`、C `blocks-push3` 轮流：

| 轮 | 线程 | A 发布 | B 发布 | C 发布 | A 算 | B 算 | C 算 |
|---:|---:|---|---|---|---|---|---|
| 1 | 1 | 66.907 | 20.414 | 19.979 | 137.659 | 124.439 | 124.914 |
| 1 | 8 | 56.008 | 39.724 | 31.905 | 217.264 | 199.565 | 130.611 |
| 2 | 1 | 24.005 | 20.377 | 13.082 | 115.571 | 135.111 | 118.761 |
| 2 | 8 | 51.529 | 43.780 | 28.950 | 134.451 | 163.365 | 169.330 |
| 3 | 1 | 26.704 | 33.069 | 14.720 | 149.954 | 265.137 | 183.125 |
| 3 | 8 | 56.435 | 167.655 | 36.903 | 161.422 | 346.611 | 207.272 |

第三组（负载 89–92，和 `mc-bamboo-blocks` 全量测试同时跑），A `blocks-step1`、C `blocks-push3` 交替五轮：

| 线程 | A 发布 | C 发布 |
|---:|---|---|
| 1 | 24.643 / 24.551 / 24.637 / 42.340 / 27.130 | 13.892 / 13.304 / 13.486 / 13.485 / 12.818 |
| 8 | 56.808 / 74.820 / 74.896 / 205.177 / 92.227 | 51.223 / 35.912 / 30.586 / 45.650 / 67.682 |

单线程那一行最稳：每刻 0.49 → 0.27 ms（−45%）。8 线程时发布这一段里还有唤醒线程池、
`begin_entity_tick` 等开销，跟着同机负载大幅起伏，只看方向。

### 24.5 掉落物合并（`item_merge_density_stress`）

500 个单件物品，7 线程 80 刻，每个版本一次跑两轮（`round` 0 / 1）× 两种间距。实体刻 p50 / p99（µs）、
80 刻累计的算 / 发布（ms）；两边 80 刻后存活实体都是间距 0.1 剩 15 个、间距 8 剩 500 个。
A `blocks-step1`、B `blocks-push3`，负载 113–115：

| 次序 | 版本 | 间距 0.1：p50 / p99，算，发布 | 间距 8：p50 / p99，算，发布 |
|---:|---|---|---|
| 1 | A | 166 / 1270，17.955，3.685；170 / 1278，12.058，3.607 | 411 / 1674，27.511，11.945；396 / 1333，25.637，11.672 |
| 2 | B | 137 / 980，13.345，2.059；139 / 675，8.348，2.282 | 295 / 849，19.351，7.123；577 / 1456，40.076，7.051 |
| 3 | A | 173 / 1687，15.086，3.761；182 / 1865，15.928，3.868 | 453 / 1889，29.711，13.274；419 / 1116，24.928，12.484 |
| 4 | B | 142 / 1198，15.135，2.322；142 / 672，8.242，2.270 | 282 / 1114，18.172，6.832；541 / 2624，46.702，6.860 |
| 5 | A | 177 / 1700，15.661，3.720；133 / 1405，10.481，3.008 | 439 / 714，21.389，11.712；547 / 5435，42.632，11.557 |
| 6 | B | 136 / 1005，15.588，2.329；136 / 677，7.736，2.283 | 324 / 543，19.456，6.971；300 / 985，20.693，6.560 |

间距 8 时物品互相够不着、不合并，这里的变化主要来自发布阶段；间距 0.1 时算阶段里含合并寻邻。

### 24.6 行为统计

全部 19 个 `mob_stress` 场景（`MOB_STRESS_SCENE` 不设，7 线程，`MOB_STRESS_WARM=50 MOB_STRESS_MEASURE=100`，
碰撞上限 8、降频开、独立寻路阶段缺省预算），改前 `blocks-fix` 和最终 `blocks-push3` 各跑一遍，
取每个场景的实体数、寻路（请求 / 展开 / 成功 / 失败 / 去重 / 成功率）、推挤命令和挤压命中、
大脑与 POI、结构查询次数、视线（候选 / 射线 / 推挤命令）几行（去掉耗时和缓存命中率），
133 行逐行相同。例如 `chase-obstacles`：请求 5.0、展开 568.8、成功 5.0 / 刻；`tower-1x1`：
推挤命令 2800.0 / 刻；`pasture-2000`：推挤命令 1896.8 / 刻。

同一次跑的耗时（每个版本只跑一遍、先 A 后 B，负载 88–92，不是交替对照，只作参考）。
列依次是实体刻 p50、寻路累计、推挤累计、算、发布（ms / 刻）：

| 场景 | 改前 `blocks-fix` | 最终 `blocks-push3` |
|---|---|---|
| `pasture-500` | 3.218 / 0.069 / 4.201 / 3.289 / 0.548 | 2.258 / 0.052 / 0.869 / 1.742 / 0.615 |
| `pasture-2000` | 14.641 / 0.311 / 25.455 / 12.178 / 3.658 | 10.500 / 0.162 / 7.752 / 7.497 / 3.129 |
| `chase-flat` | 2.546 / 3.589 / 0.076 / 1.329 / 1.845 | 1.811 / 1.132 / 0.044 / 1.208 / 0.831 |
| `chase-obstacles` | 2.731 / 2.300 / 0.083 / 1.319 / 1.626 | 1.584 / 0.824 / 0.046 / 1.027 / 0.651 |
| `chase-crowd` | 3.313 / 2.390 / 0.257 / 1.753 / 1.833 | 2.829 / 1.084 / 0.167 / 1.912 / 0.998 |
| `tower-1x1` | 2.858 / 0.017 / 4.615 / 2.748 / 0.366 | 1.909 / 0.011 / 1.765 / 1.403 / 0.226 |
| `tower-3x3` | 2.997 / 0.052 / 3.970 / 2.284 / 0.384 | 2.260 / 0.044 / 1.677 / 1.690 / 0.288 |
| `mixed-natural` | 0.805 / 0.033 / 0.016 / 0.623 / 0.117 | 0.860 / 0.012 / 0.011 / 0.767 / 0.113 |
| `distant-2000` | 4.754 / 0.034 / 0.350 / 2.205 / 2.237 | 4.417 / 0.019 / 0.198 / 2.262 / 1.822 |
| `village-40` | 0.642 / 0.033 / 0.018 / 0.810 / 0.081 | 0.556 / 0.015 / 0.011 / 0.538 / 0.034 |
| `village-200` | 3.487 / 0.177 / 0.157 / 3.313 / 0.456 | 2.871 / 0.094 / 0.063 / 2.777 / 0.207 |
| `hall-100` | 1.400 / 0.404 / 0.044 / 1.680 / 0.095 | 1.186 / 0.182 / 0.027 / 1.203 / 0.074 |
| `hall-n` | 2.596 / 0.670 / 0.059 / 2.573 / 0.450 | 1.863 / 0.246 / 0.034 / 1.911 / 0.262 |
| `pod-100` | 4.720 / 0.358 / 0.362 / 2.114 / 0.269 | 3.658 / 0.165 / 0.171 / 1.081 / 0.101 |
| `unemployed-60` | 0.675 / 0.102 / 0.033 / 0.837 / 0.122 | 0.580 / 0.065 / 0.019 / 0.537 / 0.056 |
| `night-village-100` | 1.425 / 0.039 / 0.063 / 1.404 / 0.098 | 1.393 / 0.027 / 0.044 / 1.388 / 0.101 |
| `guardian-tower-300` | 1.886 / 0.008 / 0.933 / 1.526 / 0.226 | 1.494 / 0.005 / 0.371 / 1.348 / 0.190 |
| `structure-spawn` | 4.148 / 0.062 / 0.021 / 1.023 / 0.154 | 4.591 / 0.026 / 0.015 / 0.730 / 0.066 |
| `monument-spawn` | 4.435 / 0.133 / 0.029 / 0.915 / 0.269 | 4.413 / 0.058 / 0.020 / 0.803 / 0.149 |

## 25. `director_pipeline_bench --scopes`：按作用域拆开一根柱的时间和分配

流水线自带的计数只有 terrain / features / light 三段的总数。要看一段内部（等别的线程、各种地物、
解析配置、克隆方块、光照引擎的几步）用 `--scopes`：

```bash
cargo build --release -p mc-bamboo-game --features pipeline-bench --example director_pipeline_bench
target/release/examples/director_pipeline_bench --chunks 6 --threads 1 --seed 20261116 --scopes
target/release/examples/director_pipeline_bench --chunks 6 --threads 8 --seed 20261116 --scopes
```

平常那行 CSV 之后多打一张表，按独占时间从大到小：

```text
scope,calls/col,excl_ms/col,time%,allocs/col,alloc%,KiB/col
light.run,1.00,4.5303,5.93,97.9,0.08,238.8
```

- 每列都除以交付的柱数。`excl_ms` 是**独占墙钟**：进入子作用域时父作用域的表停掉，所以各行可以
  直接相加；被别的进程抢走的时间也算在里面，机器忙时只看占比和交替对照的相对值。
- `allocs` / `KiB` 来自基准自己的全局分配器（`alloc`、`alloc_zeroed`、`realloc` 各算一次，
  `realloc` 记新大小），记到当时最内层的作用域。
- `(no scope)` 是不在任何作用域里的时间，主要是空转的世界线程，不用看。
- `--threads 1` 没有重复计算和互相等待，看的是单价；`--threads 8` 多出来的次数（比如同一个结构
  起点算了几遍）和 `*.wait_inflight` 两行才是并行时的损失。不要和 `--s0` 一起用。
- 名字：`feature:<种类>` 是一种地物的放置，`place:<结构类型>` 是结构件放置，`start:<结构>` 是生成
  起点；地形内部的 `biomes` / `noise_density` / `surface` 等沿用 `wg-perf` 的阶段名。

加作用域：`let _scope = mc_bamboo_core::scope_profile::scope("名字");`，名字带变量时用
`scope_with_prefix`。没开 `scope-profile` 特性（只有 `pipeline-bench` 会开）时守卫是零大小、调用点
编译后什么都不剩，不影响正式构建。最多 512 个不同的名字、嵌套 64 层。

### 25.1 生成吞吐的端到端对照（fly-20 / genload-heavy）

基准只量流水线本身；整服要看假玩家真的收到多少区块。改前、改后各编一个 `bamboo-loadtest`
（改前的源码用 `git archive <提交>` 导到工作树的 `target/agent-tmp/` 下面单独编，编完删掉），同一个
端口交替跑，先停上一个再起下一个：

```bash
cargo build --release -p mc-bamboo-loadtest      # 两个版本各拷一份
# fly-20：缺省世界是超平坦，量的是流水线的固定开销和主线程
BAMBOO_PROFILE=5 BAMBOO_PROFILE_ISLANDS=1 bamboo-loadtest-<A|B> serve --addr 127.0.0.1:35070 \
    --view-distance 8 --max-players 500 --server-defaults --director-mode thread --chunk-worker-threads 8
bamboo-loadtest-<A|B> --addr 127.0.0.1:35070 --bots 20 --pattern fly --layout spread --ramp 3 \
    --duration 42 --json client.json
# genload-heavy：真实地形（种子 20261116）+ 700 生物和机器 + 20 名飞行玩家，两端都带 --scenario
... serve ... --scenario genload-heavy
bamboo-loadtest-<A|B> --addr 127.0.0.1:35070 --scenario genload-heavy --bots 20 --pattern fly \
    --layout spread --ramp 3 --duration 60 --json client.json
```

读数（都只取客户端第 10 秒到结束前 1 秒）：

- **客户端收区块包/s**：`client.json` 里 `seconds[].chunks_in` 在窗口内的均值（20 人合计）。
- **待发至写缓冲**：服务端 5 秒报告里的 `chunk_latency_us`（区块进待发集合到写进连接出站缓冲），
  均值按样本数加权，p95 取各份报告 p95 的中位数。直方图按对数分桶，5 秒附近一档约 0.26 s；积压
  严重时发得出去的区块大多等了 5 秒上下，p95 就停在 4.7–5.2 s 这几档上，这时看均值和区块包数更准。
- **交付 / 加载**：`chunks_delivered`（每刻交付的柱）、`loaded_chunks`。
- **峰值 RSS**：服务端跑的时候每 2 秒 `ps -o rss=` 一次取最大。吞吐上去以后同一时间加载着的区块
  也多（飞行时收回跟不上交付），峰值 RSS 要和 `loaded_chunks` 一起看。

## 26. 已有大存档读写的测量（2026-12-04，分支 `perf-large-save`）

改动和一致性证据见 [performance-optimizations.md 第 49 节](performance-optimizations.md)。这一节只记
命令和原始数字。同机另有 5 个代理在编译和测试，1 分钟负载 19–127；所有对照都是同一时间段里交替跑的，
跨小节不要相减。每一步的「改前」二进制是上一步的提交（加上同一份测量代码）编出来的。

### 26.1 命令

夹具（单柱，15 次取中位）：

```bash
cargo test --release -p mc-bamboo-storage --no-run      # 改前改后各拷一份测试二进制
<测试二进制> chunk_nbt_cost --ignored --nocapture --test-threads=1
```

真实世界（每柱均值和中位；`--rounds 3` 时取各轮中位里最小的那个）：

```bash
cargo build --release -p mc-bamboo-game --example save_codec_bench   # 改前改后各拷一份
save_codec_bench --world <世界目录> --rounds 3
save_codec_bench --world <世界目录> --rounds 3 --only names          # 按名查方块
save_codec_bench --world <世界目录> --rounds 5 --only sync --scratch <临时目录>
save_codec_bench --world <世界目录> --rounds 30 --only decode &       # 给 sample 采样
sample <pid> 10 -mayDie -file decode.txt
```

样本世界：压测服务端 `normal-20-fly` 场景生成的主世界，2599 柱，实体文件 327 个，POI 57 个，未压缩区块
NBT 187.8 MiB，盘上压缩后 14.83 MiB。

整服复开飞行（每次复制一份世界；临时计时打印不提交）：

```bash
RUST_LOG=info /usr/bin/time -l bamboo-loadtest serve --addr 127.0.0.1:35150 --view-distance 8 \
    --max-players 500 --server-defaults --director-mode thread --chunk-worker-threads 8 \
    --scenario normal-20-fly --world-dir <世界副本> < <控制台管道>
# 服务端启动后约 30 秒往控制台管道写 save-all flush
bamboo-loadtest --addr 127.0.0.1:35150 --bots 4 --pattern fly --layout spread --speed 8 \
    --duration 40 --ramp 2 --chunk-trace --trace-json trace.json --json client.json
```

### 26.2 真实世界整体对照（`c40b59739` → `7b7b07d47`，中位 ms/柱）

改前二进制用 `c40b59739` 的源码加同一份 `save_codec_bench`（把改前没有的 `sync_batch`、`is_dirty` 两处去掉，
`RegionCompression::decompress` 改成 `pub`）单独编出来。

| 段 | 改前 A1（负载 91） | 改后 B1（负载 76） | 改前 A2（负载 71） | 改后 B2（负载 59） |
|---|---:|---:|---:|---:|
| 解压 | 0.061 | 0.042 | 0.060 | 0.041 |
| NBT 建树 | 0.042 | 0.028 | 0.041 | 0.028 |
| 整柱解码 | 0.730 | 0.077 | 0.721 | 0.077 |
| 整柱编码 | 0.357 | 0.063 | 0.350 | 0.064 |
| 压缩 | 0.462 | 0.231 | 0.480 | 0.231 |
| 压缩后（MiB） | 14.83 | 15.20 | 14.83 | 15.20 |

四次的编码摘要都是 `cf86e67eaecf0e5e`，往返差异都是 214 柱 / 61 个实体文件 / 0 个 POI。

### 26.3 起点（真实世界，`a24b21ca7`，12:25，负载 34）

| 段 | 中位（ms/柱） |
|---|---:|
| 解压 | 0.060 |
| NBT 建树 | 0.029 |
| 整柱解码 | 0.213 |
| 整柱编码 | 0.326 |
| 压缩 | 0.462 |

### 26.4 夹具 `chunk_nbt_cost`（中位）

段哈希懒算（`c40b59739` → `a24b21ca7`，12:13，负载 77），A1 / B1 / A2 / B2：

| 项 | 改前 A1 | 改后 B1 | 改前 A2 | 改后 B2 |
|---|---:|---:|---:|---:|
| 超平坦解码（µs） | 567.4 | 63.2 | 569.4 | 62.0 |
| 超平坦组装（µs） | 529.8 | 43.6 | 550.2 | 43.0 |
| 丰富柱解码（ms） | 2.730 | 2.453 | 2.742 | 2.334 |
| 丰富柱组装（ms） | 1.997 | 1.550 | 2.066 | 1.547 |

（B1 那一轮超平坦编码 347 µs 是同机尖峰，B2 为 171 µs。）

全部提交（`c40b59739` → `02de60dc3`，13:51，负载 95）：

| 项 | 改前 A1 | 改后 B1 | 改前 A2 | 改后 B2 |
|---|---:|---:|---:|---:|
| 超平坦编码（µs） | 165.8 | 21.2 | 172.5 | 21.1 |
| 超平坦解码（µs） | 548.1 | 44.4 | 567.7 | 42.9 |
| 丰富柱编码（µs） | 730.5 | 506.6 | 730.6 | 493.8 |
| 丰富柱解码（ms） | 2.780 | 1.963 | 2.747 | 1.915 |
| 　解压（µs） | 101.0 | 82.0 | 104.3 | 78.7 |
| 　NBT 建树（µs） | 715.0 | 465.3 | 690.3 | 471.5 |
| 　组装（ms） | 2.060 | 1.422 | 1.956 | 1.445 |
| 丰富柱压缩后（字节） | 22318 | 22579 | 22318 | 22579 |

读盘一遍直方图（`02de60dc3` → `7b7b07d47`，14:05，负载 21）：

| 项 | 改前 A1 | 改后 B1 | 改前 A2 | 改后 B2 |
|---|---:|---:|---:|---:|
| 超平坦编码（µs） | 21.3 | 20.8 | 20.1 | 21.3 |
| 超平坦解码（µs） | 40.9 | 33.0 | 42.3 | 33.3 |
| 超平坦组装（µs） | 27.3 | 19.8 | 28.1 | 20.0 |
| 丰富柱编码（µs） | 483.5 | 480.3 | 503.9 | 488.0 |
| 丰富柱解码（ms） | 1.824 | 2.218 | 1.946 | 2.141 |
| 　NBT 建树（µs） | 452.0 | 507.0 | 458.0 | 496.0 |
| 　组装（ms） | 1.375 | 1.420 | 1.368 | 1.424 |

丰富柱的 NBT 建树这一步代码没动，差别是两个二进制之间的噪声。

### 26.5 真实世界，逐步对照（中位 ms/柱，A1 / B1 / A2 / B2）

| 提交 | 1 分钟负载 | 项 | 改前 A1 | 改后 B1 | 改前 A2 | 改后 B2 |
|---|---|---|---:|---:|---:|---:|
| `c4d58ebbc` 调色板按整字 | 19–27 | 编码 | 0.355 | 0.053 | 0.324 | 0.055 |
| | | 解码 | 0.220 | 0.192 | 0.215 | 0.185 |
| `3399e0e98` NBT 整块读写 | 46–52 | NBT 建树 | 0.042 | 0.030 | 0.043 | 0.030 |
| | | 编码 | 0.059 | 0.055 | 0.060 | 0.055 |
| | | 解码 | 0.187 | 0.177 | 0.194 | 0.184 |
| `cdaf9fc47` 解码借用 | 103–127 | 解码 | 0.179 | 0.152 | 0.171 | 0.147 |
| `055a9aeba` zlib-rs | 74–79 | 压缩 | 0.491 | 0.246 | 0.496 | 0.248 |
| | | 解压 | 0.060 | 0.043 | 0.065 | 0.044 |
| `7b7b07d47` 一遍直方图 | 20–22 | 解码 | 0.149 | 0.077 | 0.149 | 0.077 |
| | | 编码 | 0.055 | 0.065 | 0.054 | 0.064 |

`7b7b07d47` 这一对的编码差别是代码对齐：采样里多出来的都在 `packed_for_disk` 自身，两个二进制里这个函数
反汇编逐条相同（改后末尾多 4 个 `nop`），入口地址按 64 字节取模为 44 和 28。

zlib-rs 那一对的压缩后总大小：miniz_oxide 14.83 MiB，zlib-rs 15.20 MiB（盘上原文件 14.83 MiB）。

按名查方块（`fc6c83314`，305235 个调色板项，ns/次）：改前 131.1 / 128.9，改后 21.4 / 21.3。

复用压缩器（没提交，负载 88–102，压缩中位）：每柱新建 0.476 / 0.481，复用 0.464 / 0.478。

### 26.6 落盘

逐个 `F_FULLFSYNC` 和「逐个 `fsync` + 一次 `F_FULLFSYNC`」的原型（24 个改过的文件，ms）：
128.6 / 11.9，124.3 / 8.2，109.8 / 7.2；没改过的文件逐个 `F_FULLFSYNC` 0.0 / 0.0 / 40.5。

`save_codec_bench --only sync`（22 个区域文件各改写 16 个区块后落盘，ms，交替 5 轮）：

| 轮 | 逐个 `sync` | `sync_batch` |
|---:|---:|---:|
| 1 | 95.88 | 9.39 |
| 2 | 95.90 | 8.31 |
| 3 | 97.54 | 8.36 |
| 4 | 94.21 | 10.39 |
| 5 | 90.73 | 10.60 |

### 26.7 解码采样（真实世界，占整柱解码的比例）

| 部分 | 改前 `02de60dc3` | 改后 `7b7b07d47` |
|---|---:|---:|
| 整柱解码样本数 | 7569 | 3271 |
| NBT 建树 `read_named` | 18% | 32% |
| 每个下标计数 `index_counts` | 34% | — |
| 越界检查（区块 NBT 一遍、建容器一遍） | 8% + 8% | — |
| 一遍直方图 `histogram_for` | — | 18% |
| 天空光源表 `fill_from` | 8% | 15% |

### 26.8 整服复开飞行（负载 27–46）

| 运行 | 交付区块 | 延迟 p50 / p95 / p99 / max（ms） | `save_all` / 快照 / 存玩家（ms） | IO 压缩 / 写 / 同步（ms，文件数） | saving → success（ms） | 落后 | 指令 / 周期（G） |
|---|---:|---|---|---|---:|---|---|
| 改前 1 | 2033 | 289 / 700 / 1386 / 1759 | 1296.0 / 92.8 / 1202.8 | 109.0 / 20.2 / 217.1（36） | 3056 | 1259 ms | 834.2 / 216.5 |
| 改后 1 | 2027 | 263 / 690 / 732 / 747 | 36.9 / 25.1 / 11.5 | 37.0 / 12.5 / 16.3（36） | 266 | — | 746.7 / 192.2 |
| 改前 2 | 2027 | 305 / 620 / 1084 / 1469 | 1363.5 / 88.6 / 1274.6 | 107.8 / 19.5 / 121.1（36） | 3524 | 1327、56 ms | 824.6 / 210.5 |
| 改后 2 | 2027 | 263 / 529 / 634 / 863 | 42.6 / 27.0 / 15.2 | 35.5 / 11.5 / 12.7（36） | 246 | — | 743.5 / 188.3 |

改前 `c40b59739`，改后 `02de60dc3`（不含 `7b7b07d47`），都加同一份临时计时打印。延迟是假玩家从区块进入
视距到收到它的时间（`--chunk-trace`）；交付区块数受飞行速度限制。`save_all` 是世界线程上从开始到提交完
栅栏的时间，「存玩家」= 存完玩家的累计时间减去快照的累计时间。

## 27. 红石计划刻和光照更新的逐刻固定工作量测量（2026-12-04，分支 `perf-redstone-light`）

改动和一致性的证据见 [performance-optimizations.md 第 50 节](performance-optimizations.md)。
这一节只记命令和原始数字。M4 Pro（14 核），同机另有 5 个代理在编译和测试；所有对照都是
同一时间段里交替跑的，跨小节不要相减。

### 27.1 命令

```bash
CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo build --release -p mc-bamboo-loadtest
# 每个版本拷一份二进制，然后交替跑：
RUST_LOG=warn bamboo-loadtest tick-bench --scenario spread-16 --warm 400 --ticks 6000 [--redstone-cache]
```

输出里用到的行：

- `process counters per tick: instructions=… cycles=…`：计时窗口前后各读一次 `proc_pid_rusage`
  （`RUSAGE_INFO_V4`），整个进程退役的指令数和周期数除以刻数；非 macOS 不打印。
- `world thread cpu ms per tick`：世界线程的 `CLOCK_THREAD_CPUTIME_ID`。
- `allocations: … per_tick=`：计数分配器在计时窗口里的分配次数。
- `phase scheduled_ticks ms_per_tick=` / `phase light_updates ms_per_tick=`：岛的阶段直方图在计时窗口
  里的合计除以刻数。

采样：`sample <pid> 12 -file …` 对 30000 刻的长跑采 12 秒，按调用树算包含时间和自身时间。

整服：`bamboo-loadtest serve --scenario spread-16 --max-players 500 --view-distance 8`
（`BAMBOO_PROFILE=5`，套 `/usr/bin/time -l`），打出 `bench scenario ready` 后连 1 名站立假玩家
（`--bots 1 --pattern stand --layout cluster --duration 45 --ramp 1`），结束后给服务端发 SIGINT。
阶段只取场景搭好以后、去掉第一份的 5 秒报告，按刻数加权平均。

### 27.2 各步交替对照（spread-16，6000 刻；没注明的都是缓存关）

每行一次运行，按运行先后排。`insn` / `cyc` 是每刻的进程指令数 / 周期数，`cpu` 是世界线程
CPU ms / 刻，`sched` / `light` 是阶段 ms / 刻，`alloc` 是分配次数 / 刻；`load` 是开跑时的 1 分钟负载。

```text
# 属性槽表（p1）和行为表（p2），三个版本轮流
base round=1 load=79.24 insn=21086550 cyc=4042158 cpu=1.1659 alloc=764.2 sched=0.7896 light=0.3911
p1 round=1 load=82.62 insn=19749909 cyc=3782326 cpu=1.0825 alloc=768.3 sched=0.7102 light=0.3883
p2 round=1 load=85.66 insn=18855790 cyc=3713187 cpu=1.0570 alloc=764.8 sched=0.8010 light=0.5176
base round=2 load=85.03 insn=21091423 cyc=4120712 cpu=1.1890 alloc=767.6 sched=0.8258 light=0.3857
p1 round=2 load=84.97 insn=19749678 cyc=3830337 cpu=1.0900 alloc=767.0 sched=0.7071 light=0.4001
p2 round=2 load=78.85 insn=18857918 cyc=3462014 cpu=0.9692 alloc=765.5 sched=0.6293 light=0.3307
base round=3 load=79.98 insn=21076427 cyc=3937083 cpu=1.1080 alloc=762.3 sched=0.7669 light=0.3587
p1 round=3 load=80.15 insn=19748342 cyc=3591884 cpu=1.0026 alloc=766.6 sched=0.6665 light=0.3555
p2 round=3 load=79.10 insn=18861324 cyc=3690535 cpu=1.0195 alloc=764.3 sched=0.7107 light=0.3953

# 邻居队列（p3）和调色板乘法求商（p4，否决）
p2 round=1 load=118.31 insn=18858809 cyc=3540594 cpu=1.0092 alloc=767.2 sched=1.1829 light=0.5559
p3 round=1 load=121.80 insn=18659479 cyc=3605888 cpu=1.0479 alloc=469.1 sched=1.1151 light=0.6414
p4 round=1 load=119.90 insn=19000381 cyc=3719710 cpu=1.0729 alloc=472.7 sched=1.1013 light=0.7395
p2 round=2 load=123.04 insn=18868649 cyc=3670296 cpu=1.0701 alloc=766.0 sched=0.8052 light=0.4246
p3 round=2 load=122.84 insn=18655111 cyc=3661418 cpu=1.0598 alloc=465.4 sched=0.8653 light=0.4960
p4 round=2 load=124.96 insn=19006972 cyc=3646173 cpu=1.0362 alloc=471.3 sched=0.6803 light=0.3953
p2 round=3 load=125.20 insn=18867062 cyc=3807109 cpu=1.0861 alloc=767.6 sched=0.9284 light=0.4682
p3 round=3 load=118.57 insn=18673077 cyc=3599233 cpu=1.0010 alloc=471.9 sched=0.5996 light=0.3416
p4 round=3 load=108.29 insn=18992601 cyc=3717079 cpu=1.0205 alloc=465.9 sched=0.7554 light=0.4508

# 光照单格访问（p5）
p3 round=1 load=80.05 insn=18669239 cyc=3391519 cpu=0.9258 alloc=471.5 sched=0.5874 light=0.3633
p5 round=1 load=76.61 insn=16653719 cyc=3130388 cpu=0.8478 alloc=471.9 sched=0.6105 light=0.2386
p3 round=2 load=70.51 insn=18661082 cyc=3344636 cpu=0.8997 alloc=472.0 sched=0.4898 light=0.2777
p5 round=2 load=66.62 insn=16651339 cyc=3097074 cpu=0.8436 alloc=470.9 sched=0.5129 light=0.2160
p3 round=3 load=63.45 insn=18664145 cyc=3342926 cpu=0.9035 alloc=465.2 sched=0.5637 light=0.3616
p5 round=3 load=63.65 insn=16655777 cyc=3062338 cpu=0.8141 alloc=466.6 sched=0.5364 light=0.2302

# 红石线每邻居读一次（p6）
p5 round=1 load=39.83 insn=16651846 cyc=2985896 cpu=0.7652 alloc=468.1 sched=0.4468 light=0.1879
p6 round=1 load=37.04 insn=15262211 cyc=3072507 cpu=0.8408 alloc=471.4 sched=0.5088 light=0.2448
p5 round=2 load=37.92 insn=16651817 cyc=3404482 cpu=0.9551 alloc=468.6 sched=0.7514 light=0.2857
p6 round=2 load=45.47 insn=15270833 cyc=3092407 cpu=0.8331 alloc=471.5 sched=0.4837 light=0.2415
p5 round=3 load=44.31 insn=16654992 cyc=3303787 cpu=0.8856 alloc=472.6 sched=0.5454 light=0.2167
p6 round=3 load=43.96 insn=15263200 cyc=3006876 cpu=0.7985 alloc=473.1 sched=0.4387 light=0.2069

# 录制层散列和快照（p7）：先开缓存三轮，再关缓存两轮
p6 round=1 load=102.44 insn=17407669 cyc=3385648 cpu=0.9063 alloc=488.1 sched=0.6224 light=0.2376
p7 round=1 load=98.80 insn=16185991 cyc=3463890 cpu=0.9834 alloc=484.7 sched=0.8815 light=0.3685
p6 round=2 load=95.77 insn=17356725 cyc=3493330 cpu=0.9575 alloc=483.2 sched=0.7849 light=0.2917
p7 round=2 load=94.68 insn=16171020 cyc=3150174 cpu=0.8347 alloc=486.9 sched=0.5014 light=0.2201
p6 round=3 load=94.14 insn=17392466 cyc=3423408 cpu=0.9264 alloc=488.0 sched=0.6818 light=0.2547
p7 round=3 load=86.02 insn=16136887 cyc=3387090 cpu=0.9497 alloc=483.6 sched=0.8277 light=0.3471
p6 round=1 load=90.18 insn=15257402 cyc=2860827 cpu=0.7398 alloc=470.5 sched=0.4072 light=0.1901
p7 round=1 load=83.52 insn=15275765 cyc=2914204 cpu=0.7547 alloc=471.6 sched=0.4111 light=0.1928
p6 round=2 load=77.95 insn=15254229 cyc=2925357 cpu=0.7584 alloc=469.6 sched=0.4074 light=0.1937
p7 round=2 load=72.67 insn=15274224 cyc=2939973 cpu=0.7677 alloc=470.8 sched=0.4158 light=0.1952

# 录制层缓存越界统计开关（p8），开缓存
p7 round=1 load=148.26 insn=16188278 cyc=3143159 cpu=0.8678 alloc=486.7 sched=0.6048 light=0.2715
p8 round=1 load=143.72 insn=16116871 cyc=3097480 cpu=0.8420 alloc=482.1 sched=0.6532 light=0.2899
p7 round=2 load=138.86 insn=16165229 cyc=3143957 cpu=0.8700 alloc=488.1 sched=0.5645 light=0.2586
p8 round=2 load=135.78 insn=16122604 cyc=3039136 cpu=0.8211 alloc=484.9 sched=0.5645 light=0.2379
p7 round=3 load=140.60 insn=16209537 cyc=3102204 cpu=0.8485 alloc=486.9 sched=0.5716 light=0.2435
p8 round=3 load=132.42 insn=16137919 cyc=3093345 cpu=0.8406 alloc=487.7 sched=0.5690 light=0.2374

# 基点对最终（final 和 p8 是同一个二进制，cmp 相同）：关缓存四轮，开缓存三轮
base round=1 load=61.10 insn=21081108 cyc=3995499 cpu=1.0738 alloc=764.4 sched=0.7956 light=0.4096
final round=1 load=61.65 insn=15274148 cyc=3038927 cpu=0.8224 alloc=471.8 sched=0.6181 light=0.2881
base round=2 load=60.32 insn=21076748 cyc=3808300 cpu=0.9897 alloc=766.8 sched=0.5633 light=0.2656
final round=2 load=52.75 insn=15264778 cyc=3009774 cpu=0.7930 alloc=468.9 sched=0.4414 light=0.2054
base round=3 load=49.80 insn=21076360 cyc=3850995 cpu=1.0049 alloc=767.4 sched=0.5647 light=0.2689
final round=3 load=46.78 insn=15266733 cyc=3009092 cpu=0.7863 alloc=470.1 sched=0.4210 light=0.2070
base round=4 load=44.07 insn=21077142 cyc=3913389 cpu=1.0330 alloc=764.6 sched=0.6495 light=0.3211
final round=4 load=42.38 insn=15264605 cyc=3052106 cpu=0.8065 alloc=469.7 sched=0.4763 light=0.2406
base round=1 load=43.39 insn=23872181 cyc=4265936 cpu=1.1121 alloc=784.9 sched=0.6894 light=0.2736
final round=1 load=40.96 insn=16177899 cyc=3056214 cpu=0.7929 alloc=487.8 sched=0.4598 light=0.1937
base round=2 load=38.48 insn=23898264 cyc=4316407 cpu=1.1378 alloc=783.9 sched=0.7682 light=0.3073
final round=2 load=38.10 insn=16104029 cyc=3046386 cpu=0.7872 alloc=486.2 sched=0.4530 light=0.1923
base round=3 load=35.53 insn=23821058 cyc=4201707 cpu=1.0911 alloc=783.3 sched=0.6701 light=0.2678
final round=3 load=33.46 insn=16155490 cyc=3045363 cpu=0.7928 alloc=482.5 sched=0.4656 light=0.1962
```

### 27.3 光照重复计数（临时插桩，不提交）

在方块光 / 天空光引擎的入队、传播、写格处加计数，spread-16 跑 6000 刻（12000 轮，每刻方块光、
天空光各一轮）：

```text
LIGHTSTATS checks=34782 dec=8976597 inc=10301772 inc_prop=10285400 writes=20466404 distinct=17646632 rounds=12000 maxwork=213770 inc_enq=10301772 dec_enq=8976597
```

`inc_prop / inc` = 99.84%（增强入队里真的往外传播的比例），`writes / distinct` = 1.16（同一轮里每个
被写的格平均写几次）。

### 27.4 采样

基点（11589 个样本）里 `run_block_ticks` 6466、`run_light_updates` 3116；计划刻自身时间的前几项：
`RegionLevel::block_state` 1331、`PalettedContainer::get` 959、`PropertySlot::find` 641、
`ported_behaviour` 515、`memcmp` 382 + 71、`from_name` 231、`add_and_run` 243；光照里
`LightStorage::column` 1447。

p6（属性、行为、队列、光照、红石线五项之后）`run_block_ticks` 2912 个样本的包含时间：

```text
   2868  98.5% Diode::tick
   2143  73.6% RedstoneWire::neighbor_changed
   1982  68.1% redstone_wire::update_power_strength
    338  11.6% RedstoneWire::update_shape
     32   1.1% Diode::neighbor_changed
      9   0.3% Observer::tick
      7   0.2% RedstoneLamp::neighbor_changed
```

### 27.5 整服 spread-16

两组，每组 4 次，每次一个新服务端进程（1 名站立假玩家，45 秒）。第一组按 基点 / 最终 / 最终 / 基点，
第二组反过来。阶段列是稳态 5 秒报告按刻数加权的均值（ms）；指令数、周期数是 `/usr/bin/time -l` 记的
整个服务端进程（含开服搭场景，约 10 秒的区块生成）。负载是这次运行前后的 1 分钟负载。

| 组 | 版本 | 负载 | 刻数 | 整刻 | 岛忙 | 计划刻 | 光照 | 随机刻 | 实体 | 进程指令（G） | 进程周期（G） |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 一 | 基点 | 23–20 | 805 | 3.807 | 3.045 | 0.742 | 0.476 | 0.910 | 0.711 | 157.87 | 44.30 |
| 一 | 最终 | 20–47 | 806 | 4.337 | 3.572 | 0.792 | 0.473 | 1.189 | 0.880 | 151.71 | 47.59 |
| 一 | 最终 | 47–51 | 806 | 5.260 | 4.111 | 0.936 | 0.481 | 1.370 | 1.050 | 153.07 | 47.44 |
| 一 | 基点 | 51–38 | 804 | 3.971 | 3.260 | 0.975 | 0.603 | 0.988 | 0.485 | 154.94 | 45.00 |
| 二 | 最终 | 28–38 | 805 | 4.001 | 3.320 | 0.677 | 0.454 | 1.134 | 0.818 | 152.56 | 45.58 |
| 二 | 基点 | 38–59 | 804 | 5.657 | 4.563 | 1.105 | 0.811 | 1.318 | 1.025 | 158.01 | 46.48 |
| 二 | 基点 | 59–77 | 803 | 4.584 | 3.611 | 0.820 | 0.652 | 1.072 | 0.841 | 158.27 | 48.09 |
| 二 | 最终 | 77–126 | 804 | 5.639 | 4.485 | 0.975 | 0.596 | 1.535 | 1.110 | 152.03 | 48.84 |

进程指令数四次最终全低于四次基点：均值 157.27 → 152.34 G（−3.1%），按每次约 805 刻折算每刻少约
610 万条，和逐刻基准（每刻少 581 万条）对得上。阶段耗时跟着负载漂移，连按理只会变快的随机刻、实体两项
在最终几次里也高 20% 以上（最终几次碰上的负载更高）；拿同一次运行里的随机刻作分母，计划刻 / 随机刻
从 0.85 降到 0.65、光照 / 随机刻从 0.59 降到 0.38（四次平均），方向和逐刻基准一致，但不据此承诺
整服毫秒数。

## 28. 追踪同步：子段、微基准和整服对照（2026-12-04，分支 `perf-viewers`）

对应 `performance-optimizations.md` 第 51 节（追踪同步：玩家配对增量……）。同机另有 5 个
代理在编译和测试，1 分钟负载 18–125；每组对照都是同一段时间里交替跑的，只看相对值。

### 子段

`BAMBOO_PROFILE=<秒>` 的报告里，`entity_sync_and_tracking` 下面多了四个子段（「每刻合计」，开了
`BAMBOO_PROFILE_ISLANDS=1` 时是各岛之和）：

| 子段 | 内容 |
|---|---|
| `player_pairing` | `entity_sync::pairing::update_pairings`：玩家之间的进入 / 离开判定和发包 |
| `player_sync` | 每名玩家的移动、头部朝向、元数据、装备等周期派送（`send_changes`） |
| `entity_tracking_sync` | 非玩家实体追踪（`entity_tracking::sync_with_port`） |
| `waypoints` | 定位栏（`waypoints::tick`） |

### 微基准

都是 `#[ignore]` 的测试，用 release 跑，老写法和新写法在同一个进程里交替计时（或两个测试二进制
交替跑），先比字节再计时：

```sh
cargo test --release -p mc-bamboo-game --lib entity_sync::pairing::tests::pairing_bench_wander -- --ignored --nocapture
BENCH_RADIUS=64 cargo test --release -p mc-bamboo-game --lib entity_sync::pairing::tests::pairing_bench_wander -- --ignored --nocapture
BENCH_PLAYERS=200 BENCH_RADIUS=24 BENCH_ROUNDS=2 BENCH_TICKS=200 cargo test --release -p mc-bamboo-game --lib entity_sync::pairing::tests::pairing_bench_wander -- --ignored --nocapture
cargo test --release -p mc-bamboo-game --lib links::tests::dispatch_bench -- --ignored --nocapture
cargo test --release -p mc-bamboo-game --lib waypoints::tests::waypoint_bench_wander -- --ignored --nocapture
cargo test --release -p mc-bamboo-protocol --lib compression::tests::small_frames_bench -- --ignored --nocapture
```

玩家配对（`PAIRING-BENCH`，`full` 是留在 `entity_sync/reference.rs` 里的老写法，`unsettled_pairs`
是新写法最后一刻落在可见距离边上、每刻都要重判的对数）：

| 时间 / 负载 | 人数 / 半径 / 刻 | 老写法 µs/刻 | 新写法 µs/刻 | 倍数 | `unsettled_pairs` |
|---|---|---|---|---|---|
| 12:00 / 48 | 80 / 8 / 400 | 135.594 / 111.786 / 114.620 / 106.666 | 13.102 / 12.288 / 13.540 / 12.894 | 10.35 / 9.10 / 8.47 / 8.27 | 0 |
| 12:00 / 48 | 80 / 64 / 400 | 105.859 / 113.585 | 21.094 / 42.543 | 5.02 / 2.67 | 1140 / 560 |
| 12:00 / 48 | 80 / 160 / 400 | 108.973 / 160.318 | 21.907 / 93.909 | 4.97 / 1.71 | 1230 / 2200 |
| 12:01 / 39 | 200 / 24 / 200 | 824.404 / 765.553 | 66.710 / 74.998 | 12.36 / 10.21 | 0 |

批量派送（`DISPATCH-BENCH`，80 人人互见，每刻每人 40 字节发给其余 79 人；13:02，负载 52）：

| 轮 | 逐个 µs/刻 | 并排 µs/刻 |
|---|---|---|
| 0 | 124.344 | 87.053 |
| 1 | 104.732 | 71.150 |
| 2 | 115.367 | 78.667 |
| 3 | 115.941 | 78.507 |

定位栏（`WAYPOINT-BENCH`，80 人游走，3 轮 × 400 刻，每次一个测试二进制；B 是改前，C 是只做记忆
和过期连接并排走，C2 是最终版；每刻字节三轮分别是 78496.4 / 78468.2 / 78307.3，所有版本相同）：

| 时间 / 负载 | 次序 | µs/刻（3 轮） |
|---|---|---|
| 12:47–12:49 / 45–68 | C | 220.696 / 221.690 / 212.728 |
| | B | 254.828 / 289.955 / 285.440 |
| | C | 221.932 / 216.762 / 217.137 |
| | B | 258.146 / 266.117 / 267.951 |
| | C | 210.619 / 219.872 / 204.359 |
| | B | 248.980 / 249.610 / 253.706 |
| 12:53–12:54 / 29–33 | C2 | 122.326 / 123.861 / 122.647 |
| | B | 249.132 / 253.104 / 250.913 |
| | C2 | 124.044 / 124.474 / 124.781 |

小包直写（`SMALL-FRAMES-BENCH`，150 个 20–60 字节的包、阈值 256，一批 5961 字节；13:16–13:20，
负载 79–114）：老写法 2.253 / 2.620 / 2.448 / 3.121、2.366 / 2.578 / 2.877 / 2.634 µs/批，新写法
1.505 / 1.953 / 2.899 / 2.688、1.549 / 2.697 / 2.218 / 1.686 µs/批。

### 整服

压测二进制在工作树里另编一份放到 `target/agent-tmp/` 下，同一台机器上交替跑；每次：

```sh
BAMBOO_PROFILE=5 BAMBOO_PROFILE_ISLANDS=1 RUST_LOG=info \
  bamboo-loadtest serve --addr 127.0.0.1:<端口> --view-distance 8 --max-players 500 \
  --server-defaults --director-mode thread --chunk-worker-threads 8 [--scenario islands-8]
bamboo-loadtest --addr 127.0.0.1:<端口> [--scenario islands-8] --bots 80 --pattern wander \
  --layout cluster --ramp 3 --duration 42 --json client.json
```

取客户端开始 10 秒后、结束前 1 秒内完整的 5 秒报告（每次 5–6 份），按样本数加权平均；p99 是各份
p99 的平均。进程指令数和周期数是 `/usr/bin/time -l` 的整进程合计。版本：A 基点 `c40b59739`；
As 基点加子段；B / Bs 加配对增量（Bs 带子段）；C 中间版（定位栏还没按接收方攒帧）；D 最终版
`2369e276e`（不含小包直写，那部分在连接任务里）。

wander-80（ms；子段列依次是 `player_pairing` / `player_sync` / `entity_tracking_sync` / `waypoints`）：

| 运行 | 开始 | 负载前–后 | 追踪同步 | 整刻 均值 / p99 | 岛忙 | 子段 | KiB/s/人 | 指令 / 周期（G） |
|---|---|---|---|---|---|---|---|---|
| w1-A1 | 12:20:50 | 100.3–68.2 | 1.054 | 6.506 / 23.506 | 4.978 | — | 71.10 | 120.72 / 44.67 |
| w1-B1 | 12:21:33 | 68.2–41.2 | 0.703 | 5.532 / 32.855 | 3.879 | — | 72.55 | 122.91 / 45.02 |
| w1-B2 | 12:22:15 | 41.2–25.4 | 0.602 | 3.970 / 16.672 | 3.060 | — | 71.89 | 120.52 / 46.36 |
| w1-A2 | 12:22:58 | 25.4–18.7 | 0.649 | 3.095 / 5.330 | 2.620 | — | 71.60 | 121.88 / 44.77 |
| w2-B1 | 12:23:57 | 17.7–24.6 | 0.885 | 6.402 / 22.020 | 4.727 | — | 71.93 | 121.45 / 47.22 |
| w2-A1 | 12:24:39 | 24.6–39.5 | 0.941 | 5.278 / 13.736 | 4.069 | — | 70.20 | 122.68 / 47.59 |
| w2-B2 | 12:25:21 | 39.5–31.9 | 0.878 | 5.551 / 16.777 | 4.513 | — | 72.44 | 122.74 / 49.49 |
| w2-A2 | 12:26:04 | 31.9–20.8 | 0.666 | 3.022 / 8.039 | 2.638 | — | 72.23 | 124.33 / 48.35 |
| w3-As1 | 12:32:36 | 44.9–26.9 | 0.625 | 2.950 / 6.187 | 2.541 | 0.116 / 0.059 / 0.112 / 0.257 | 71.85 | 123.36 / 46.34 |
| w3-Bs1 | 12:33:19 | 26.9–20.3 | 1.016 | 7.149 / 20.762 | 5.192 | 0.028 / 0.122 / 0.223 / 0.483 | 70.78 | 123.76 / 47.55 |
| w3-Bs2 | 12:34:01 | 20.3–32.0 | 0.789 | 4.605 / 11.429 | 3.888 | 0.022 / 0.094 / 0.176 / 0.367 | 71.81 | 121.47 / 47.81 |
| w3-As2 | 12:34:44 | 32.0–22.4 | 0.783 | 4.372 / 15.903 | 3.425 | 0.146 / 0.071 / 0.149 / 0.313 | 72.22 | 123.05 / 48.36 |
| w4-C1 | 12:39:06 | 21.1–26.7 | 0.772 | 5.191 / 16.690 | 4.178 | 0.030 / 0.081 / 0.197 / 0.322 | 71.17 | 121.89 / 49.56 |
| w4-Bs1 | 12:39:48 | 26.7–31.1 | 0.721 | 4.961 / 18.140 | 3.760 | 0.020 / 0.082 / 0.174 / 0.340 | 72.62 | 122.41 / 49.42 |
| w4-Bs2 | 12:40:31 | 31.1–30.4 | 1.131 | 6.928 / 25.585 | 5.525 | 0.032 / 0.129 / 0.271 / 0.519 | 71.52 | 120.45 / 46.88 |
| w4-C2 | 12:41:14 | 30.4–26.8 | 0.522 | 3.323 / 8.861 | 2.681 | 0.014 / 0.048 / 0.128 / 0.242 | 72.04 | 121.97 / 48.25 |
| f-wAs1 | 13:10:48 | 59.5–41.3 | 1.085 | 6.672 / 20.552 | 5.149 | 0.203 / 0.097 / 0.218 / 0.424 | 71.38 | 122.71 / 46.98 |
| f-wD1 | 13:11:32 | 41.3–87.2 | 1.089 | 8.522 / 24.747 | 6.901 | 0.038 / 0.125 / 0.288 / 0.436 | 72.58 | 120.38 / 47.87 |
| f-wD2 | 13:12:15 | 87.2–117.5 | 1.093 | 7.655 / 19.504 | 6.529 | 0.039 / 0.099 / 0.271 / 0.457 | 70.72 | 117.68 / 45.82 |
| f-wAs2 | 13:12:59 | 117.5–99.3 | 1.377 | 7.953 / 44.040 | 6.373 | 0.222 / 0.184 / 0.233 / 0.554 | 71.88 | 121.65 / 46.03 |

islands-8（ms；子段是 8 个岛的和；`flush` 是刻末主控把各岛链路里攒的字节交给连接任务（`Links::flush`）的阶段）：

| 运行 | 开始 | 负载前–后 | 追踪同步 | 整刻 均值 / p99 | 岛忙 | `flush` | 子段 | KiB/s/人 | 指令 / 周期（G） |
|---|---|---|---|---|---|---|---|---|---|
| f-iD1 | 13:13:42 | 99.3–97.0 | 0.342 | 12.754 / 37.749 | 5.687 | 0.590 | 0.020 / 0.043 / 1.761 / 0.639 | 37.51 | 790.61 / 258.09 |
| f-iAs1 | 13:14:29 | 97.0–106.7 | 0.313 | 12.827 / 34.393 | 5.432 | 0.584 | 0.063 / 0.042 / 1.565 / 0.609 | 45.40 | 768.87 / 245.82 |
| f-iAs2 | 13:15:14 | 106.7–102.9 | 0.299 | 11.149 / 33.974 | 4.906 | 0.561 | 0.040 / 0.036 / 1.496 / 0.584 | 39.36 | 780.16 / 245.67 |
| f-iD2 | 13:16:01 | 102.9–107.9 | 0.288 | 9.770 / 23.488 | 4.398 | 0.552 | 0.022 / 0.038 / 1.491 / 0.521 | 44.36 | 771.12 / 242.47 |

读法：`player_pairing` 在每一组里都稳定地降到 1/4–1/7（0.116 / 0.146 → 0.028 / 0.022；0.203 / 0.222
→ 0.038 / 0.039；islands-8 0.063 / 0.040 → 0.020 / 0.022）。其余列和整刻耗时跟着负载走：同一个 A
在负载 18–25 时整刻 3.1 ms、在 100 时 6.5 ms，比版本差大得多，所以定位栏和派送的改善看微基准。
每人每秒收到的字节两边交错（wander 70.2–72.6），没有变多；islands-8 的 37.5–45.4 含区块，随区块
加载的快慢起伏。

### 采样

压测服务端稳态时 `sample <pid> 10 -file …`，按函数名合并调用树后看
`bamboo-island-*` 线程。最终版 wander-80（13:17，负载 125–110）：岛线程 `run_detached_island` 下
501 个样本，`Links::flush` 62 个，其中 `Outbound::push_outgoing` 57 个、tokio `wake_by_val` 53 个
（`transition_to_notified_by_val` 26，`schedule_task` 26，其中远程队列抢锁 14、条件变量唤醒 7）；
`waypoints::tick` 28 个。基点同场景：941 个样本里 `waypoints::tick` 64 个。

## 29. 出站唤醒和非玩家实体追踪：微基准、整服对照和采样（2026-12-04，分支 `perf-viewers`）

对应 `performance-optimizations.md` 第 52 节（出站唤醒按岛攒批……）。同机另有约 5 个代理在
编译和测试，1 分钟负载 21–143；每组对照都是同一段时间里交替跑的，只看相对值。

### 微基准

```sh
# 出站唤醒：80 条连接；BENCH_ISLANDS 个岛同时刷出，BENCH_CLIENT_US 是客户端发包间隔（0 不发）
cargo test --release -p mc-bamboo-server --lib connection::outbound::tests::wake_bench -- --ignored --nocapture
BENCH_ISLANDS=8 BENCH_CLIENT_US=200 cargo test --release -p mc-bamboo-server --lib connection::outbound::tests::wake_bench -- --ignored --nocapture
# 非玩家实体追踪：一个 islands-8 的岛（BENCH_PLAYERS / BENCH_DROPS / BENCH_MOBS 可调）
cargo test --release -p mc-bamboo-game --lib entity_tracking::tests::island_tracking_bench -- --ignored --nocapture
```

出站唤醒（`WAKE-BENCH`，每轮 300 刻，µs/刻是放进去加交接的时间，8 个岛时是各岛之和）：

| 时间 / 负载 | 岛 / 客户端间隔 | 当场叫醒 | 延后叫醒 |
|---|---|---|---|
| 13:55 / 81–124 | 1 / 不发 | 13.290 / 13.447 / 12.548 / 12.849 | 13.305 / 13.212 / 12.795 / 13.343 |
| 14:05 / 28–21 | 1 / 200 µs | 10.091 / 10.735 / 9.792 / 9.397 | 7.087 / 8.766 / 9.129 / 8.188 |
| 14:05 / 28–21 | 8 / 不发 | 139.866 / 146.778 / 135.942 / 133.234 | 51.541 / 44.571 / 50.133 / 49.959 |
| 14:05 / 28–21 | 8 / 200 µs | 144.178 / 149.372 / 142.405 / 135.684 | 44.911 / 42.001 / 46.633 / 43.937 |

非玩家实体追踪（`ISLAND-TRACKING-BENCH`，10 人、256 个掉落物、90 只生物，3 轮 × 400 刻，两个测试
二进制 A / B / A / B 交替；0 是改前（`c8202bfe1`），1 是静止实体只重判边界带，2 是再加元数据就地比较）：

| 时间 / 负载 | 对照 | A µs/刻 | B µs/刻 |
|---|---|---|---|
| 14:48 / 93–95 | 0 对 1 | 69.525 / 61.933 / 82.811；48.500 / 48.326 / 51.916 | 37.445 / 41.746 / 41.689；38.464 / 40.172 / 38.654 |
| 15:13 / 47 | 0 对 1 | 47.004 / 48.250 / 46.975；46.451 / 45.440 / 45.458 | 38.571 / 37.266 / 36.442；37.034 / 36.910 / 36.268 |
| 15:11 / 50 | 1 对 2 | 36.470 / 35.844 / 36.120；36.594 / 36.509 / 35.975 | 31.786 / 32.694 / 31.580；31.347 / 32.562 / 31.432 |
| 15:30 / 63 | 0 对 3 | 46.670 / 45.318 / 45.244；45.187 / 44.894 / 45.086 | 29.482 / 30.299 / 29.884；29.765 / 30.423 / 29.960 |
| 15:29 / 67–63 | 0 对 3，80 人、117 只生物、无掉落物，200 刻 | 96.485 / 96.563 / 97.882；96.798 / 97.831 / 97.221 | 97.222 / 97.172 / 95.748；94.922 / 96.024 / 96.462 |

最后两行的 0 是 `c8202bfe1` 的 `entity_tracking.rs` 配上现在的基准（多了 `BENCH_PLAYERS` / `BENCH_DROPS`），3 是
最终版。wander 形状（80 人挤在一起、生物每刻都在动、没有静止的掉落物）两边一样：动了的实体照旧全量重判，
这次的两处都只省静止实体和掉落物的活，没有变慢。

### 整服

命令和取数方法同上一节（`BAMBOO_PROFILE=5 BAMBOO_PROFILE_ISLANDS=1`，80 人，42 秒，取客户端开始 10 秒
后、结束前 1 秒内完整的 5 秒报告按样本数加权）。版本：D 是上一节的最终版（`6e678f0bc`），E 加出站
唤醒（`c8202bfe1`），F 再加静止实体边界带（`9f4415605`），G 再加元数据就地比较（`8d0182811`）。子段
列依次是 `player_pairing` / `player_sync` / `entity_tracking_sync` / `waypoints`，islands-8 是 8 个岛的和。

| 运行 | 开始 | 负载前–后 | 追踪同步 | 整刻 均值 / p99 | 岛忙 | `flush` | 子段 | KiB/s/人 | 指令 / 周期（G） |
|---|---|---|---|---|---|---|---|---|---|
| g-wD1 | 14:10:59 | 28.76–37.71 | 0.651 | 4.780 / 12.478 | 3.867 | 0.105 | 0.019 / 0.065 / 0.178 / 0.272 | 71.55 | 117.21 / 43.37 |
| g-wE1 | 14:11:42 | 37.71–51.78 | 0.943 | 7.450 / 29.570 | 5.833 | 0.130 | 0.033 / 0.092 / 0.225 / 0.409 | 70.04 | 119.11 / 46.74 |
| g-wE2 | 14:12:25 | 51.78–75.02 | 0.865 | 7.447 / 21.810 | 5.467 | 0.139 | 0.034 / 0.093 / 0.220 / 0.341 | 71.69 | 118.16 / 44.55 |
| g-wD2 | 14:13:08 | 75.02–88.60 | 0.855 | 7.764 / 21.810 | 5.534 | 0.126 | 0.032 / 0.104 / 0.218 / 0.326 | 71.51 | 118.29 / 44.73 |
| g-iD1 | 14:13:50 | 88.60–121.05 | 0.309 | 11.844 / 38.168 | 5.304 | 0.567 | 0.016 / 0.048 / 1.563 / 0.591 | 37.89 | 788.48 / 250.09 |
| g-iE1 | 14:14:35 | 121.05–142.95 | 0.361 | 12.774 / 30.618 | 5.751 | 0.624 | 0.023 / 0.053 / 1.854 / 0.669 | 40.67 | 785.83 / 251.43 |
| g-iE2 | 14:15:21 | 142.95–118.80 | 0.270 | 11.524 / 30.619 | 5.199 | 0.511 | 0.017 / 0.038 / 1.371 / 0.521 | 41.01 | 784.95 / 253.15 |
| g-iD2 | 14:16:05 | 118.80–87.03 | 0.284 | 11.215 / 34.952 | 5.068 | 0.512 | 0.018 / 0.037 / 1.470 / 0.531 | 35.08 | 803.59 / 276.13 |
| h-iE1 | 14:55:44 | 104.69–109.70 | 0.201 | 7.028 / 18.455 | 3.162 | 0.462 | 0.015 / 0.033 / 1.011 / 0.374 | 42.88 | 776.46 / 238.30 |
| h-iF1 | 14:56:31 | 109.70–88.31 | 0.238 | 10.414 / 31.038 | 4.510 | 0.502 | 0.017 / 0.032 / 1.182 / 0.446 | 39.24 | 788.28 / 246.60 |
| h-iF2 | 14:57:15 | 88.31–51.65 | 0.155 | 4.846 / 14.680 | 2.475 | 0.279 | 0.013 / 0.023 / 0.796 / 0.285 | 38.32 | 790.29 / 250.80 |
| h-iE2 | 14:57:58 | 51.65–41.72 | 0.221 | 8.704 / 27.263 | 4.030 | 0.429 | 0.018 / 0.031 / 1.130 / 0.403 | 35.87 | 801.63 / 268.87 |
| h-wE1 | 14:58:43 | 41.72–29.49 | 0.480 | 3.126 / 9.909 | 2.630 | 0.085 | 0.016 / 0.049 / 0.129 / 0.198 | 71.41 | 118.88 / 45.45 |
| h-wF1 | 14:59:25 | 29.49–38.99 | 0.837 | 5.740 / 20.272 | 4.687 | 0.142 | 0.029 / 0.098 / 0.215 / 0.324 | 71.45 | 119.55 / 47.57 |
| h-wF2 | 15:00:08 | 38.99–58.74 | 0.941 | 6.615 / 24.117 | 5.274 | 0.135 | 0.032 / 0.096 / 0.292 / 0.337 | 71.11 | 120.92 / 49.52 |
| h-wE2 | 15:00:51 | 58.74–61.77 | 0.701 | 6.498 / 30.199 | 4.786 | 0.125 | 0.023 / 0.073 / 0.198 / 0.265 | 71.15 | 118.52 / 43.49 |
| k-iE1 | 15:20:53 | 73.05–64.89 | 0.232 | 10.436 / 29.360 | 4.528 | 0.506 | 0.023 / 0.033 / 1.174 / 0.441 | 38.77 | 786.33 / 250.72 |
| k-iG1 | 15:21:38 | 64.89–52.44 | 0.240 | 10.993 / 27.263 | 4.757 | 0.547 | 0.021 / 0.034 / 1.177 / 0.487 | 39.91 | 791.24 / 253.42 |
| k-iG2 | 15:22:23 | 52.44–50.53 | 0.208 | 8.905 / 29.989 | 3.939 | 0.448 | 0.017 / 0.032 / 1.035 / 0.407 | 39.02 | 789.23 / 256.77 |
| k-iE2 | 15:23:07 | 50.53–93.66 | 0.251 | 9.160 / 27.613 | 4.018 | 0.478 | 0.017 / 0.043 / 1.269 / 0.459 | 38.34 | 791.17 / 252.10 |

读法：负载在 21–143 之间来回，整刻耗时和各子段跟着负载走，同一版本前后两轮能差 1.5 倍，
版本之间分不出来；`entity_tracking_sync` 两组的均值 E 1.071 / 1.222、F 0.989、G 1.106 ms（8 个岛合计），
差别在噪声以内。每人收到的字节没有变化（wander 70.0–71.7，islands-8 35.1–42.9 KiB/s，含区块）。所以
改善以微基准和下面的采样份额为准。

### 采样

压测服务端稳态时 `sample <pid> 10 -file …`，按函数名合并调用树后看 `bamboo-island-*` 线程
（`run_detached_island` 下的样本）。

出站唤醒（14:16–14:19，负载 87→23）：

| 运行 | 岛线程样本 | `Links::flush` | 其中 `wake_by_val` | 其中交接（`RuntimeWaking::wake_all`） |
|---|---|---|---|---|
| s-wD（wander，改前） | 343 | 10 | 5 | — |
| s-wE（wander，改后） | 523 | 3 | 1（叫醒派送任务那一次） | 1 |
| s-iD（islands-8，改前） | 4063 | 9 | 5 | — |
| s-iE（islands-8，改后） | 3489 | 5 | 3 | 3 |

上一节在负载 125 时采的改前 wander（`sample-D`）：501 个样本里 `Links::flush` 62、`wake_by_val` 53。
运行时一侧派送任务的样本在 1 个左右。

非玩家实体追踪（islands-8；`sync_with_port` 下的「自身」是内联进去的配对判定和两张表的并排走）：

| 运行 | 开始 / 负载 | 岛线程样本 | `sync_with_port` | 自身 | `send_changes` | 份额 |
|---|---|---|---|---|---|---|
| t-iE（E） | 15:01 / 62→96 | 12601 | 455 | 180 | 185 | 3.6% |
| t-iF（F） | 15:02 / 96→105 | 12349 | 378 | 160 | 147 | 3.1% |
| u-iE（E） | 15:24 / 94→113 | 9817 | 415 | 133 | 161 | 4.2% |
| u-iG（G） | 15:24 / 113→106 | 7352 | 241 | 103 | 82 | 3.3% |

u-iE 的 `send_changes` 里 `pairing_values` 35 个，u-iG 里 `pairing_values` 和就地比较合起来 4 个（掉落物不再重算）。F 版自身样本按行号
（`atos -i`）分：`seen_by` 查找约 29、找消失实体的并排走约 32、边界带判断约 15、其余零散，没有单独的大块。


## 30. 主控线程按作用域拆开：装柱、收柱、票表、召回（2026-12-04，分支 `perf-master-install`）

第 22 节修掉 POI 全表重算以后，主控剩下的时间几乎都在 `ticket_update` 和 `director_events` 两个
阶段里，而这两个计时都「包住一大串调用」，看不出具体是哪一步。这一节记怎么把主控（和 Director
线程）按函数级作用域拆开，以及拆出来的原始数字。改法和收益见
[`performance-optimizations.md` 的「主控线程装柱 / 收柱」一节](performance-optimizations.md)。

### 30.1 压测二进制上的作用域计时

`mc-bamboo-core` 的 `scope_profile`（第 25 节、`director_pipeline_bench --scopes` 那节）本来
只给流水线基准用。给 `mc-bamboo-loadtest` 加一个 `scopes` 特性，把同一套计时接到整服压测上：

```bash
cargo build --release -p mc-bamboo-loadtest --features scopes --target-dir target/scopes
```

- 特性只做两件事：打开 `mc-bamboo-core/scope-profile`，并在压测进程里装一个计数用的全局分配器。
  不开特性时（正式构建、`cargo build --release -p mc-bamboo-loadtest`）守卫是零大小，调用点编译后
  什么都不剩。
- 服务端每 5 秒打一张累计表：`bench scopes (cumulative):` 后面每行
  `scope <名字> calls=… nanos=… allocs=… bytes=…`。取窗口首尾两份相减再除以窗口内的主刻数，
  就是每刻的次数、独占墙钟和分配。
- 线程前缀由 `scope_profile::set_thread_prefix` 设：世界（主控）线程 `M:`、Director 线程 `D:`、
  岛线程 `I:`，计算池和 IO 线程不设前缀。同一个函数在主控和 Director 线程上各走多少，一眼能分开。
- `(no scope)` 是所有线程不在任何作用域里的时间之和（主要是空转和等待），不用看。

读数的坑（**先看这几条，否则会把绝对值当成正式构建的成本**）：

- **计数分配器本身很贵。** fly-20 的全进程分配约 67 万次/刻（复查第六节），每次都要原子加并归到
  当前最内层作用域，多条线程同时撞同一批计数器。同一场景下带 `scopes` 的二进制比正式构建慢约
  40%（客户端收区块包 488 vs 770 包/s）。而且服务端越慢，待派任务和待发区块的积压越大，按积压
  大小收费的那几步（整堆重排、读盘排序）本身就更贵。**所以这张表只用来看占比、找大头，以及同一
  口径下的 A/B；每一项的绝对毫秒不要当成正式构建里的成本。**
- 正式构建里的成本看三处：阶段计时（`master_busy`、`ticket_update`、`director_events`）、
  `island_partition_ns`（分区器自己计的，注意它在自查之前就记了，**不含**那次自查），以及固定
  工作量基准（`reheap_cost`、`island_invariant_cost`，见下一节）。
- `M:tick.await_islands`、`M:tick.catch_up_wait`、`M:tick.recall_wait` 是**等**，不是干活；
  `master_busy` 指标本来就把它们扣掉了。
- 分母是剖析器报的主刻数，里面含「追赶」里补跑的刻，而 `M:tick` 作用域只进真正的刻入口，所以
  `M:tick` 的 calls/tick 会略小于 1（飞行时约 0.83）。各行之间的相对大小不受影响。
- `M:tick.partition_stats` 只在 `BAMBOO_PROFILE_ISLANDS=1` 时存在，是剖析自己的开销
  （0.23–0.44 ms/刻），正式运行不付。

### 30.2 改前的主控拆分（fly-20 / genload-heavy）

服务端和客户端参数同第 22 节（视距 8、`--director-mode thread`、8 条区块线程；fly-20 是 20 名
飞行假玩家 42 秒，genload-heavy 两端都带 `--scenario genload-heavy`、60 秒），另加
`BAMBOO_PROFILE_ISLANDS=1`。窗口取客户端第 10 秒到结束前 1 秒。ms/刻是**独占**墙钟，可以直接相加，但都是带仪表的口径
（见上面的坑），正式构建里要小得多。

| `M:` 作用域（主控线程） | fly-20 ms/刻 | fly-20 次/刻 | fly-20 分配/刻 | heavy ms/刻 | heavy 次/刻 | heavy 分配/刻 |
|---|---:|---:|---:|---:|---:|---:|
| `dir.reheap` 玩家快照变了整堆重算键 | 1.604 | 51.46 | 9.1 | 2.273 | 18.71 | 9.4 |
| `tick.partition` 分区器这一刻收尾 | 0.424 | 0.83 | 696.6 | 0.526 | 1.00 | 569.3 |
| `pump.region_message` 效果发给 region | 0.268 | 25.29 | 77.9 | 0.266 | 9.05 | 38.7 |
| `dir.run_updates` 票表等级传播 | 0.259 | 1.58 | 13.7 | 0.270 | 1.73 | 13.3 |
| `dir.drive_submit` 按优先级派任务 | 0.241 | 51.46 | 182.6 | 0.163 | 18.71 | 65.7 |
| `store.rebind` 装卸时重绑邻域 | 0.208 | 29.99 | 84.3 | 0.092 | 9.97 | 53.1 |
| `dir.level_changes` 量化等级变化 | 0.173 | 1.58 | 17.3 | 0.207 | 1.73 | 16.6 |
| `mail.receive` 信箱收信 | 0.116 | 0.85 | 17.7 | 0.029 | 1.26 | 9.7 |
| `mail.light_finish` 交付前把光照算完 | 0.001 | 0.69 | 0.0 | 0.114 | 1.04 | 8.1 |
| 装柱 11 段合计（`deliver.*`，次数按列） | 0.171 | 18.9 | 154.3 | 0.111 | 5.3 | 91.1 |
| 收柱 11 段合计（`reclaim.*`，次数按列） | 0.096 | 0.37 | 24.8 | 0.045 | 0.47 | 15.2 |
| `tick.partition_stats`（只在开剖析时） | 0.302 | 0.83 | 840.1 | 0.335 | 1.00 | 604.4 |

装柱里最大的一段是 `deliver.store`（约 0.09 ms/刻、4.4 µs/列），其余十段合起来不到它的一倍；收柱
在主控上只有 0.37–0.47 列/刻（其余在岛线程上），11 段合计 0.045–0.096 ms/刻。**一根柱的装卸本身已经不是
主控的大头**（第 22 节的 POI 局部失效已经把它从 10–15 ms 降到 0.2 ms），剩下的大头是「每次派任务前
整堆重算优先级」和「分区器每刻扫一遍全部 section 自查」。

Director 线程（`D:`）同一轮 fly-20：`dir.task_done` 2.373 ms/刻（201 次/刻，11.8 µs/次）、
`dir.drive_submit` 1.615 ms/刻（615 次分配/刻）、`pump.run_task` 0.174 ms/刻。它和主控并行，只在
`recall_director` 那一下才让主控等（`director_recall_wait_us` 均值 171–195 µs/刻），所以先改主控。

### 30.3 召回与票表的归属

- `ticket_update` 这个阶段计时里，`dir.reheap` 占 fly-20 的 1.604/2.407 = 67%、heavy 的
  2.273/2.845 = 80%：绝大部分不是等级传播算法，而是传播完以后重排待派队列。
  `dir.run_updates`（真正的传播）只有 0.26–0.27 ms/刻。
- `director_events` 里最大的是 `pump.region_message`（把 Deliver / Reclaim 交给 region）和装柱本身。
- 召回 Director 的等待 0.17–0.20 ms/刻，不是瓶颈；Director 线程自己的 `task_done` 虽然有
  2.4 ms/刻，但它在另一条线程上。

### 30.4 两个固定工作量基准

作用域表指出的两个大头各配一个不带仪表的 release 基准，口径不受本机负载和积压影响：

```bash
# 整堆重算优先级：改前 / 改后的实现放在同一份数据上交替各两轮
cargo test --release -p mc-bamboo-world --lib reheap_cost -- --ignored --nocapture
# 分区器常开自查：一次全表自查的单价
cargo test --release -p mc-bamboo-game --lib island_invariant_cost -- --ignored --nocapture
```

| 待派任务数 | 整堆重算改前 | 改后 | 倍数 |
|---:|---:|---:|---:|
| 624 | 104.32 µs | 21.17 µs | 4.93× |
| 2499 | 324.24 µs | 64.24 µs | 5.05× |
| 12499 | 2805.52 µs | 891.29 µs | 3.15× |

| 加载的列 / section 数 | 自查一次（已去掉每 section 一个 Vec） |
|---|---:|
| 625 / 49 | 10.90 µs |
| 12500 / 980 | 280.78 µs |

### 30.5 整服交替对照（fly-20 两组、genload-heavy 一组）

两个 release 压测二进制（改前 `f47a2b281`、改后本分支）不带任何仪表，同一端口交替，先停上一个
再起下一个，每轮新开同种子世界。本机同时有另外 5 个代理在编译和测试，1 分钟负载在一组里会单调
漂移，所以每组按 **A B B A** 排，两边的平均负载才一致；跨组不要相减。

```bash
cargo build --release -p mc-bamboo-loadtest            # 改前、改后各拷一份
# 每轮：BAMBOO_PROFILE=5 BAMBOO_PROFILE_ISLANDS=1 ... serve --view-distance 8 --max-players 500 \
#   --server-defaults --director-mode thread --chunk-worker-threads 8 [--scenario genload-heavy]
# 客户端：--bots 20 --pattern fly --layout spread --ramp 3 --duration 42（heavy 是 60 并带场景）
```

fly-20（单位 ms，区块数 / 包数除外；p99 取各份报告 p99 的中位数）：

| 轮次 | 整刻 mean / p99 | 主控 mean | 票表阶段 mean | 岛忙 mean | 交付柱/刻 | 已加载柱 mean | 客户端区块包/s | >50 ms 的刻 | RSS 峰 MiB | 负载 |
|---|---|---|---|---|---|---|---|---|---|---|
| 一组 A1 | 40.16 / 56.62 | 4.00 | 0.647 | 36.28 | 27.5 | 3501 | 769.8 | 160 | 1559 | 85–86 |
| 一组 B1 | 35.20 / 54.53 | 3.87 | 0.799 | 30.59 | 33.8 | 7761 | 852.5 | 84 | 1843 | 83–86 |
| 一组 B2 | 30.75 / 50.33 | 3.22 | 0.608 | 26.70 | 37.7 | 8833 | 911.4 | 51 | 1992 | 80–82 |
| 一组 A2 | 29.71 / 48.23 | 2.82 | 0.505 | 25.61 | 35.4 | 10073 | 960.9 | 16 | 1965 | 77–79 |
| 二组 A1 | 38.97 / 56.62 | 4.68 | 1.269 | 35.59 | 19.9 | 2546 | 567.7 | 191 | 1126 | 74–76 |
| 二组 B1 | 39.69 / 54.53 | 3.85 | 0.874 | 34.24 | 29.1 | 5078 | 756.3 | 133 | 1422 | 77–79 |
| 二组 B2 | 31.77 / 50.33 | 3.11 | 0.598 | 27.50 | 35.8 | 9669 | 930.0 | 44 | 1551 | 79–81 |
| 二组 A2 | 41.14 / 54.53 | 4.52 | 0.861 | 34.89 | 22.3 | 2138 | 617.9 | 183 | 1275 | 81–85 |

四轮 A 平均对四轮 B 平均：整刻 37.49 → 34.35（−8.4%），p99 54.0 → 51.4（−4.9%），主控
4.01 → 3.51（−12.4%），票表阶段 0.821 → 0.720（−12.3%），交付 26.3 → 34.1 柱/刻（+29.6%），
客户端区块包 729 → 863 包/s（+18.3%），超 50 ms 的刻 137.5 → 78（−43%），已加载柱 4565 → 7835，
RSS 峰 1481 → 1702 MiB（+14.9%）。第一组负载从 86 降到 77、第二组从 74 升到 85，单轮之间的差
一半是负载，只有「同组对称平均」和两组同向的那几项可信。

genload-heavy（负载稳定在 75–80）：

| 轮次 | 整刻 mean / p99 | 主控 mean | 票表阶段 mean / p99 | 岛忙 mean | 交 / 收柱每刻 | 已加载柱 | 客户端区块包/s | >50 ms 的刻 | RSS 峰 MiB |
|---|---|---|---|---|---|---|---|---|---|
| A1 | 22.24 / 50.33 | 2.60 | 0.564 / 2.10 | 16.40 | 5.56 / 2.88 | 2741 | 113.4 | 42 | 1570 |
| B1 | 14.80 / 37.75 | 2.08 | 0.483 / 2.10 | 9.53 | 5.42 / 2.29 | 2654 | 96.5 | 15 | 1534 |
| B2 | 15.45 / 33.55 | 2.79 | 0.846 / 2.36 | 8.28 | 7.03 / 4.04 | 3751 | 120.5 | 0 | 1826 |
| A2 | 14.64 / 33.55 | 5.12 | 2.664 / 6.29 | 8.24 | 5.92 / 3.38 | 3507 | 84.4 | 1 | 1669 |

A 平均对 B 平均：整刻 18.44 → 15.13（−18.0%），p99 41.94 → 35.65（−15.0%），主控
3.86 → 2.44（−36.8%），票表阶段 1.614 → 0.665（−58.8%），超 50 ms 的刻 21.5 → 7.5，
客户端区块包 98.9 → 108.5 包/s（+9.7%），RSS 峰 1620 → 1680 MiB（+3.7%）。两轮 A 的票表阶段
是 0.564 和 2.664（单份报告最大 4.4），两轮 B 是 0.483 和 0.846（单份最大 1.2）：**改后不只是均值
低，离散也小**，这正是「按积压大小收费的整堆重排」被去掉的样子。

「待发至写缓冲」（`chunk_latency_us`）两边都被积压钉住，没有可用的信号：fly-20 四轮 A 的均值是
0.04 / 0.09 / 1.03 / 0.77 s，四轮 B 是 0.63 / 0.40 / 0.93 / 0.26 s；heavy A 3.07 s、B 3.28 s，
p95 两边都停在 4.7–5.2 s 那一档。每刻真的发给客户端的区块数（`chunks_sent`）fly 40.2 → 43.4、
客户端实收 729 → 863 包/s，这两个指标才是玩家看得到的。

## 31. 存档尾巴两项的测量（2026-12-04，分支 `perf-save-misc`）

量两件事：整服 `save-all` 时世界线程卡多久（统计 / 进度 JSON 写盘那一步），以及读档时天空光源表
那一步的耗时。两项都是改前、改后的两个二进制交替跑（A/B/A/B），每次记当时的负载——这台机器同时有
五个别的代理在编译和跑测试，负载在 40–74 之间来回，绝对值只在同一时间窗里可比。

### 31.1 整服 `save-all` 的世界线程分段计时

**临时探针**（不提交）。`World::save_all` 和 `World::save_all_players` 里各加一条 `info!`：
`save_all_ms`（世界线程这一次 `save-all` 从头到尾）、`snapshot_ms`（快照脏柱）、`players_ms`（存玩家
那一步）、`players`（在线人数），以及 `players` 内部的 `encode_ms`（编玩家 `.dat` 和两份 JSON）和
`files_ms`（把两份 JSON 交出去：改前是在世界线程上 `create_dir_all` + 写临时文件 + 改名，改后是
`Arc` 克隆加入队）。补丁留在 `target/agent-tmp/probe-patch.diff`，量完撤掉。

**场景**。先用 `bamboo-loadtest serve --world-gen ...` 生成一个 1864 柱的样本世界存到
`target/agent-tmp/sample-world`，每轮开跑前整份复制一遍（`target/agent-tmp/scripts/save_ab.sh`），
所以每轮的世界目录都一样。起服：

```text
bamboo-loadtest serve --addr 127.0.0.1:<端口> --view-distance 8 --max-players 500 \
    --server-defaults --director-mode thread --chunk-worker-threads 8 \
    --scenario normal-20-fly --world-dir <复制出来的世界>
```

假玩家：`bamboo-loadtest --bots N --pattern wander --layout cluster --speed 4.3 --duration 45
--ramp 3`，N = 4 / 20 / 80（`--max-players 500` 才放得下 80 个）。起跑 20 秒后从控制台（stdin）发
三次 `save-all flush`，每次隔 8 秒，再 `stop`。`target/agent-tmp/scripts/save_ab_all.sh` 把
「4 / 20 / 80 人 × 改前 / 改后」跑两轮，端口从 35571 往后挪。

**结果**（每轮三次 `save-all`，表里是三次的中位数，括号里是三次的最小 / 最大；`files` 是交出两份
JSON 那一步，`encode` 是编玩家 `.dat` 和两份 JSON，`snapshot` 是快照脏柱，三者都在世界线程上）：

| 人数 | 版本 | 轮 | 负载 | `files_ms` 中位数（最小 / 最大） | `save_all_ms` 中位数 | `encode_ms` | `snapshot_ms` | `Can't keep up` |
|---|---|---|---|---|---|---|---|---|
| 4 | 改前 | 1 | 55 | 136.0（118.9 / 2030.3） | 166.5 | 0.36–1.00 | 23.8–29.6 | 3 |
| 4 | 改后 | 1 | 47 | 0.011（0.010 / 0.014） | 25.7 | 0.38–0.68 | 23.6–30.3 | 0 |
| 4 | 改前 | 2 | 98 | 976.5（62.6 / 2789.0） | 1006.6 | 0.34–0.64 | 25.5–30.3 | 3 |
| 4 | 改后 | 2 | 87 | 0.012（0.011 / 0.014） | 30.7 | 0.31–0.43 | 23.4–30.0 | 0 |
| 20 | 改前 | 1 | 59 | 3360.9（92.9 / 3580.6） | 3406.1 | 1.38–4.13 | 27.7–32.9 | 3 |
| 20 | 改后 | 1 | 46 | 0.049（0.047 / 0.050） | 27.5 | 1.30–1.75 | 25.2–26.9 | 0 |
| 20 | 改前 | 2 | 66 | 1526.2（95.3 / 4937.3） | 1556.1 | 1.30–2.14 | 23.9–26.1 | 3 |
| 20 | 改后 | 2 | 49 | 0.051（0.041 / 0.052） | 31.0 | 1.26–2.17 | 25.4–30.3 | 0 |
| 80 | 改前 | 1 | 41 | 1310.9（693.6 / 10966.8） | 1353.5 | 5.18–16.01 | 26.9–29.4 | 3 |
| 80 | 改后 | 1 | 73 | 0.159（0.154 / 0.167） | 33.7 | 4.52–6.52 | 26.7–33.0 | 0 |
| 80 | 改前 | 2 | 90 | 16692.4（13762.3 / 18106.8） | 16732.4 | 4.75–7.59 | 0.0–31.9 | 2 |
| 80 | 改后 | 2 | 74 | 0.180（0.173 / 0.189） | 36.4 | 5.08–7.25 | 26.6–34.0 | 0 |

读法：改前这一步的耗时完全取决于磁盘当时有多忙，同一轮三次保存之间能差 30 倍（62 ms 到 2.8 s，
694 ms 到 11 s），因为建文件和改名要和 IO 线程给这次保存做的压缩、写入、`F_FULLFSYNC` 抢同一台盘；
人多了还要线性乘。改后这一步是一次 `Arc` 克隆加一次入队，四人 0.011 ms、20 人 0.05 ms、80 人 0.18 ms，
和负载无关，`save-all` 剩下的世界线程时间就是快照脏柱的 23–34 ms。改前每轮三次保存每次都报
`Can't keep up`，改后一次都没有。两边的 `encode_ms`（文本和 `.dat` 的序列化，仍在世界线程上）相同。

### 31.2 天空光源表那一步

`save_codec_bench` 加了 `--only light`：先把全部区块解一遍留着盒子，再只对
`SkyLightSources::fill_from(柱)` 计时（读盘组装每柱算一次）。两个二进制交替，每次 5 轮 1864 柱：

| 轮 | 负载 | 改前中位数 | 改后中位数 |
|---|---|---|---|
| 1 | 52 | 0.0125 ms/柱（总 44.8 ms，均值被负载拉高） | 0.0092 ms/柱（总 17.7 ms） |
| 2 | 54 | 0.0125 ms/柱（总 24.1 ms） | 0.0090 ms/柱（总 17.4 ms） |

整柱解码（完整 bench，3 轮，交替两次，负载 69–70）：改前 0.088 / 0.086 ms/柱，改后 0.083 / 0.083
ms/柱。光源表那一步占解码约 15%（0.0125 / 0.086），降 27% 对应整柱解码降约 4%，两组数对得上。
编码摘要两边都是 `e085af9e52fbca55`，往返差异两边都是 chunk 106 / entities 35 / poi 0（都是已知的
旧档差异，和这次改动无关）。

## 32. 读方块少查一次区块表的测量（2026-12-04，分支 `perf-block-read-cache`）

改动和一致性的证据见 [performance-optimizations.md 第 55 节](performance-optimizations.md)。这一节只记
命令和原始数字。机器同前，同机另有 5 个左右的代理在编译和测试；所有对照都是同一时间段里交替跑的，
跨小节不要相减。版本：`base` = `6c625f7e4`，`v1` = `af59cfe35`（内联），`v3` = `35b9e8cb0`（借用视图），
`v4` = `e80273b22`（调色板空表），`v5` = `v4` 加每字个数表（没提交），`v6` = `4fdd03feb`（光照视图，最终版）。

### 32.1 命令

```bash
# 逐刻固定工作量（第 27 节的工具），每个版本拷一份 release 二进制后交替跑
RUST_LOG=warn bamboo-loadtest tick-bench --scenario spread-16 --warm 400 --ticks 6000 [--redstone-cache]
# 读一次方块的拆分微基准
cargo test --release -p mc-bamboo-world --lib block_read_split -- --ignored --nocapture
# pasture-500 实体阶段（精确驱动）；套 /usr/bin/time -l 记整个测试进程的指令数
BENCH_WARMUP=200 BENCH_TICKS=2000 /usr/bin/time -l <mc_bamboo_game 测试二进制> \
  pasture_500_alloc_count --ignored --nocapture --test-threads 1
```

同柱比例是临时插桩量的（不提交）：在 `ChunkStore::block`、`ChunkStoreMut::block`、`light::Chunks::chunk`
入口记「这次的区块 / 段和上一次是否相同」和调色板位宽，跑完打印合计。

整服同第 27 节：`bamboo-loadtest serve --addr 127.0.0.1:<端口> --scenario spread-16 --max-players 500
--view-distance 8`（`BAMBOO_PROFILE=5`，套 `/usr/bin/time -l`），打出 `bench scenario ready` 后连 1 名站立
假玩家（`--bots 1 --pattern stand --layout cluster --duration 45 --ramp 1`），结束后给服务端发 SIGINT，
取 `instructions retired` / `cycles elapsed`。

### 32.2 拆分和比例

```text
# 改前（af59cfe35 之前）
BLOCK-READ-SPLIT hash 0.63 + probe 1.58 + palette 2.97 ≈ whole 6.98; cached 3.85 ns/次
# 最终版，另一个时间段
BLOCK-READ-SPLIT hash 0.62 + probe 1.46 + palette 2.30 ≈ whole 5.03; cached 3.40 ns/次

# spread-16 插桩，2000 刻
store.block       每刻 41854 次  同柱 94.80%  同段 50.86%
light Chunks      每刻  3620 次  同柱 74.64%
调色板位宽（方块）0 位 3.08M  4 位 44.1M  5 位 2.93M  6 位 2.24M  7 位 39.1M
# 借用视图上线后
ChunkStoreMut     每刻 41516 次  写后清掉造成的未命中 0.22%  换区块 5.23%  可变借用每刻 88 次
# pasture-500（精确驱动），300 刻
borrowed.block    每刻 72108 次  同柱 91.72%  同段 75.96%
```

采样（`sample <pid> 12`，`tick_unpaced` 下的自身样本）：

| 函数 | 改前（9515） | 改后（8315） |
|---|---|---|
| `PalettedContainer::get` | 1743 | 内联进下一行 |
| `RegionLevel::block_state` | 1246 | 1685 |
| 两项合计占比 | 31.4% | 20.3% |
| `LightEngine::run_light_updates` | 971 | 1050 |
| `light::Chunks::chunk` / `Chunks::state` | 183 | 148（`chunk` 内联进 `state`） |
| `LightStorage::set_stored_level` | 369 | 433 |

### 32.3 各步交替对照（spread-16，6000 刻）

列同第 27.2 节：`insn` / `cyc` 是每刻的进程指令数 / 周期数，`cpu` 是世界线程 CPU ms / 刻，
`sched` / `light` / `random` 是阶段 ms / 刻，`alloc` 是分配次数 / 刻，`load` 是开跑时的 1 分钟负载。

```text
# 内联（v1）
base round=1 load=161.76 insn=14776940 cyc=3100979 cpu=0.9008 alloc=468.1
v1   round=1 load=150.13 insn=14590377 cyc=2993580 cpu=0.8661 alloc=469.9
base round=2 load=142.71 insn=14773382 cyc=3035330 cpu=0.8697 alloc=468.8
v1   round=2 load=139.13 insn=14589254 cyc=3080838 cpu=0.8795 alloc=468.9
base round=3 load=128.38 insn=14768697 cyc=2989561 cpu=0.8605 alloc=467.1
v1   round=3 load=118.35 insn=14589048 cyc=3117011 cpu=0.8997 alloc=465.9

# 借用视图（v3）
v1 round=1 load=71.87 insn=14585288 cyc=2787234 cpu=0.7940 alloc=470.8
v3 round=1 load=71.40 insn=12948870 cyc=2504723 cpu=0.7135 alloc=471.0
v1 round=2 load=69.50 insn=14592464 cyc=2937219 cpu=0.8292 alloc=472.1
v3 round=2 load=72.65 insn=12948922 cyc=2462721 cpu=0.6807 alloc=472.9
v1 round=3 load=68.11 insn=14573098 cyc=2831881 cpu=0.7925 alloc=468.3
v3 round=3 load=65.78 insn=12951815 cyc=2490180 cpu=0.6935 alloc=472.1

# 调色板空表（v4）和每字个数表（v5，否决）
v3 round=1 load=47.56 insn=12942991 cyc=2644824 cpu=0.7310 alloc=470.3
v4 round=1 load=47.34 insn=12723702 cyc=2605088 cpu=0.7320 alloc=470.1
v5 round=1 load=50.28 insn=12725874 cyc=2452771 cpu=0.6553 alloc=472.1
v3 round=2 load=48.41 insn=12941132 cyc=2419404 cpu=0.6253 alloc=471.1
v4 round=2 load=45.42 insn=12723930 cyc=2552478 cpu=0.6888 alloc=471.3
v5 round=2 load=47.38 insn=12732167 cyc=2542381 cpu=0.6823 alloc=468.5
v3 round=3 load=47.11 insn=12943788 cyc=2524314 cpu=0.6631 alloc=472.4
v4 round=3 load=44.86 insn=12718548 cyc=2469710 cpu=0.6669 alloc=469.2
v5 round=3 load=43.51 insn=12737823 cyc=2591989 cpu=0.7409 alloc=469.3

# 光照视图（v6）
v4 round=1 load=72.25 insn=12718068 cyc=2676050 cpu=0.7415 alloc=465.8
v6 round=1 load=73.43 insn=12480897 cyc=2630794 cpu=0.7381 alloc=466.6
v4 round=2 load=72.40 insn=12725313 cyc=2628762 cpu=0.7115 alloc=471.7
v6 round=2 load=69.48 insn=12492900 cyc=2769094 cpu=0.7842 alloc=471.4
v4 round=3 load=81.06 insn=12729308 cyc=2742031 cpu=0.7725 alloc=472.4
v6 round=3 load=87.22 insn=12480266 cyc=2668173 cpu=0.7408 alloc=470.1

# 改前对最终版
base round=1 load=29.09 insn=14776757 cyc=2790584 cpu=0.7361 alloc=471.6 sched=0.4577 light=0.1999 random=0.0726
v6   round=1 load=29.57 insn=12474950 cyc=2334168 cpu=0.6302 alloc=467.5 sched=0.4844 light=0.2624 random=0.0877
base round=2 load=37.37 insn=14771365 cyc=2900668 cpu=0.7805 alloc=468.9 sched=0.4747 light=0.1996 random=0.0746
v6   round=2 load=36.70 insn=12472275 cyc=2363210 cpu=0.6301 alloc=467.0 sched=0.3554 light=0.1826 random=0.0619
base round=3 load=35.20 insn=14770800 cyc=3081037 cpu=0.8406 alloc=465.9 sched=0.5859 light=0.2394 random=0.1027
v6   round=3 load=33.82 insn=12481499 cyc=2400319 cpu=0.6494 alloc=470.2 sched=0.5365 light=0.2684 random=0.0802
# 同上，--redstone-cache
v6   round=1 load=43.22 insn=13353786 cyc=2556321 cpu=0.6823 alloc=489.3
base round=1 load=45.76 insn=15653468 cyc=3107216 cpu=0.8227 alloc=487.2
v6   round=2 load=46.42 insn=13363532 cyc=2552350 cpu=0.6914 alloc=482.6
base round=2 load=50.39 insn=15619535 cyc=3089537 cpu=0.8223 alloc=482.5
```

阶段毫秒数在 0.1 ms 量级、跟着负载漂，指令数几轮之间差 0.1% 以内。

`pasture-500`（精确驱动），`base` / `v6` 是两份 `mc_bamboo_game` release 测试二进制；第一组只搭场景
（预热 0、计时 1 刻），量搭场景本身的指令；`insn` / `cyc` 是整个测试进程的合计：

```text
gbase warm=0   ticks=1    load=84.36 insn=1388263738  cyc=354899561
gv6   warm=0   ticks=1    load=84.36 insn=1354266162  cyc=348234487
gbase warm=200 ticks=2000 load=80.01 insn=74387980093 cyc=17589524170 allocs/tick mean=10428.8 time p50=1.957ms
gv6   warm=200 ticks=2000 load=75.68 insn=66328782842 cyc=16764050828 allocs/tick mean=10428.8 time p50=1.864ms
gbase warm=200 ticks=2000 load=70.66 insn=74322519314 cyc=17426108094 allocs/tick mean=10428.8 time p50=1.989ms
gv6   warm=200 ticks=2000 load=68.45 insn=66468587494 cyc=16145423198 allocs/tick mean=10428.8 time p50=1.830ms
gv6   warm=200 ticks=2000 load=63.38 insn=66390792307 cyc=15999256231 allocs/tick mean=10428.8 time p50=1.810ms
gbase warm=200 ticks=2000 load=63.27 insn=74505806821 cyc=17416815922 allocs/tick mean=10428.8 time p50=1.961ms
```

### 32.4 整服 spread-16

每行一次运行，按运行先后排；`insn` / `cyc` 是整个服务端进程（含搭场景）的合计，阶段是场景搭好以后、
去掉第一份 5 秒报告、按刻数加权的 ms / 刻。

| 运行 | 负载（前→后） | 指令 | 周期 | 随机刻 | 计划刻 | 光照 | 实体 | 整刻 |
|---|---|---|---|---|---|---|---|---|
| base | 46.0→39.9 | 70.22G | 25.67G | 1.199 | 0.851 | 0.445 | 0.876 | 4.080 |
| v6 | 39.9→41.0 | 67.01G | 24.27G | 1.031 | 0.591 | 0.355 | 0.740 | 3.675 |
| v6 | 41.0→29.6 | 66.58G | 23.01G | 1.104 | 0.569 | 0.426 | 0.757 | 3.876 |
| base | 29.6→52.0 | 69.69G | 24.41G | 1.413 | 1.042 | 0.550 | 1.104 | 5.275 |
| v6 | 49.1→56.4 | 67.00G | 24.63G | 1.536 | 0.856 | 0.553 | 1.023 | 5.632 |
| base | 60.1→41.0 | 70.04G | 24.32G | 1.341 | 0.903 | 0.549 | 0.976 | 5.138 |
| base | 44.1→38.8 | 69.61G | 23.43G | 1.102 | 0.697 | 0.477 | 0.785 | 4.148 |
| v6 | 36.4→27.4 | 67.54G | 22.04G | 0.801 | 0.454 | 0.253 | 0.566 | 2.665 |

指令均值 69.89G → 67.03G（−4.1%）。阶段毫秒数同一版本两次能差一倍，只作旁证。

### 32.5 实体并行驱动的线程本地缓存（否决）

`ReadOnlyWorld` 换成「线程本地记上一个区块 + 每次借用独有的编号」的版本，同一个微基准里加一项：

```text
BLOCK-READ-SPLIT hash 0.62 + probe 1.46 + palette 2.30 ≈ whole 5.03; cached 3.40, shared 11.50 ns/次
```

`pasture-500` 4 条实体线程（`run_entity_ticks(4, …)`，200 + 2000 刻）整个测试进程的指令数，A = 不缓存、
B = 线程本地缓存：A 64.02G / 64.07G / 64.08G，B 65.11G / 65.28G / 65.22G（+1.8%）。

### 32.6 验收

最终提交 `419fdb8a6`，对拍汇总（`mc-bamboo-vanilla` 和 `cache_diff` 都是这一提交的 release 二进制）：

```text
[oracle java --weather clear]                  total: 10436 cases, 10264 pass, 0 fail, 0 blocked, 172 excluded
[oracle java --weather clear --redstone-cache] total: 10436 cases, 10264 pass, 0 fail, 0 blocked, 172 excluded
[machine java]                     MACHINE RESULT: 0 mismatches
[light java]                       LIGHT RESULT: 0 mismatches
[entity-oracle java]               ENTITY ORACLE: 163 cases, 3513 steps, 0 mismatches
[move-oracle java]                 MOVE ORACLE: 116 cases, 0 mismatches
[gen-light java]                   gen-light: 0 mismatches
[light-pipeline java]              light-pipeline: 0 mismatches
[light-pipeline java --structures] light-pipeline: 0 mismatches
[mob-oracle java --show 2000]      mob oracle: 237 mismatches（和改前相同）
cache_diff 4000                    合计：0 刻不一致
cache_diff 4000 immediate          合计：0 刻不一致
```

协议探针：`tools/probe.sh . 35600` 和 `PROBE_ISLANDS=default PROBE_ISLAND_THREADS=default tools/probe.sh . 35610`
都是 `PROBE RESULT 948/948 checks passed`，正常关服，`WORLD-DIR RESULT` 通过。

## 33. 找几个实体不再克隆整张实体表的测量（2026-12-05，分支 `perf-live-entities`）

改动和一致性的证据见 [performance-optimizations.md 第 56 节](performance-optimizations.md)。这一节只记
命令和原始数字。机器同前，同机另有几个代理在编译和测试，每组都记了开跑时的 1 分钟负载；所有对照都是
同一时间段里交替跑的，跨小节不要相减。版本：`base` = `d872fcbdd`（只加了基准），`new` = `f18223a5e`
（全部改动）。

### 33.1 命令

```bash
# 每个版本编一份 release 测试程序 / 压测程序，拷到 target/agent-tmp/bin/ 下交替跑
cargo test --release -p mc-bamboo-blocks --lib --no-run
cargo build --release -p mc-bamboo-loadtest
# 固定工作量基准：每项单独起进程；BENCH_SCAN_ROUNDS=0 只搭场景，用来扣掉搭场景的指令
BENCH_SCAN_ENTITIES=2000 BENCH_SCAN_ROUNDS=20 BENCH_SCAN_ONLY=<项> /usr/bin/time -l \
    <blocks 测试程序> entity::scan_bench::live_entity_scans --ignored --nocapture --exact
# 平常的刻
RUST_LOG=warn bamboo-loadtest tick-bench --scenario islands-8 --warm 200 --ticks 1500
```

`SCAN-BENCH` 行的 `ns/op` 是每次的墙钟（这里只抄 p50），`allocs/op` 是本线程的分配次数（测试程序的
计数分配器）；`insn/op` =（整进程指令 − 只搭场景那次的指令）/ 次数，改后只做 20 次时这个差落在搭场景的
抖动里，可能是负数。`conduit_ticks` 的「次」是刻（`rounds × 40`）。

调用频率是临时插桩量的（不提交）：14 处入口各包一层，记次数、克隆的实体数和耗时，次数到 2 的整数次幂
时打一行，跑完打印合计。`mob_stress` 全部场景用 `MOB_STRESS_THREADS=7 MOB_STRESS_WARM=50
MOB_STRESS_MEASURE=100`（每场景 3 轮），`tick-bench` 各场景 `--warm 200 --ticks 1200`。

### 33.2 调用频率

```text
# mob_stress 19 个场景（7 线程）+ tick-bench 6 个场景，每场景 13 个调用点的合计：325 行全是 calls=0
SCAN-PROBE-TOTAL pasture-500-t7 site=conduit calls=0 cloned=0 ns=0
SCAN-PROBE-TOTAL islands-8 site=painting_survives calls=0 cloned=0 ns=0
...
# 场景：chase-crowd chase-flat chase-obstacles distant-2000 guardian-tower-300 hall-100 hall-n
#       mixed-natural monument-spawn night-village-100 pasture-2000 pasture-500 pod-100
#       structure-spawn tower-1x1 tower-3x3 unemployed-60 village-200 village-40
#       islands-8 islands-heavy-8 islands-roam islands-shuttle spread-16 dims-portal
# 同一插桩跑基准（2000 个实体，每项 5 次）：5 次放画调了 painting_survives 128–255 次（每个候选变体一次）
SCAN-PROBE site=painting_survives calls=128 cloned=256000 ns=601572167
SCAN-PROBE site=conduit calls=8 cloned=16009 ns=34544835
SCAN-PROBE site=knot_interact_1 calls=4 cloned=8016 ns=15577416
```

### 33.3 固定工作量基准，2000 个实体，每项 20 次，A/B/A/B

```text
conduit_ticks base round=1 load=45.50 insn/op=925656 p50=0 allocs/op=418.0
conduit_ticks new round=1 load=45.50 insn/op=-2576 p50=0 allocs/op=1.1
conduit_ticks base round=2 load=45.50 insn/op=923931 p50=0 allocs/op=418.0
conduit_ticks new round=2 load=45.50 insn/op=-5044 p50=0 allocs/op=1.1
conduit_refresh base round=1 load=45.50 insn/op=38072339 p50=5346125 allocs/op=16748.5
conduit_refresh new round=1 load=45.50 insn/op=166407 p50=2292 allocs/op=43.9
conduit_refresh base round=2 load=45.50 insn/op=37848325 p50=4984958 allocs/op=16748.5
conduit_refresh new round=2 load=45.50 insn/op=121650 p50=2125 allocs/op=43.9
painting_place base round=1 load=45.50 insn/op=3425757522 p50=429819042 allocs/op=1567209.9
painting_place new round=1 load=47.03 insn/op=2393549 p50=101292 allocs/op=42.0
painting_place base round=2 load=47.03 insn/op=3425621289 p50=456074625 allocs/op=1567209.9
painting_place new round=2 load=42.38 insn/op=2461572 p50=95125 allocs/op=42.0
item_frame_survives base round=1 load=42.38 insn/op=73639178 p50=7970583 allocs/op=33344.0
item_frame_survives new round=1 load=42.38 insn/op=61696 p50=416 allocs/op=0.1
item_frame_survives base round=2 load=42.38 insn/op=73627343 p50=7654334 allocs/op=33344.0
item_frame_survives new round=2 load=42.38 insn/op=36392 p50=417 allocs/op=0.1
knot_get base round=1 load=42.38 insn/op=37937398 p50=4861875 allocs/op=16704.0
knot_get new round=1 load=42.38 insn/op=10980 p50=42 allocs/op=0.1
knot_get base round=2 load=42.38 insn/op=37857860 p50=4942167 allocs/op=16704.0
knot_get new round=2 load=42.38 insn/op=13544 p50=42 allocs/op=0.1
lead_bind base round=1 load=42.38 insn/op=112089987 p50=10120709 allocs/op=33410.4
lead_bind new round=1 load=42.38 insn/op=218021 p50=1667 allocs/op=3.0
lead_bind base round=2 load=42.38 insn/op=113092127 p50=10935458 allocs/op=33410.3
lead_bind new round=2 load=42.38 insn/op=256955 p50=1667 allocs/op=3.0
knot_interact base round=1 load=42.38 insn/op=149209470 p50=20411625 allocs/op=66817.9
knot_interact new round=1 load=42.38 insn/op=30835 p50=8542 allocs/op=30.4
knot_interact base round=2 load=42.38 insn/op=148595804 p50=19411000 allocs/op=66817.9
knot_interact new round=2 load=42.38 insn/op=14490 p50=8250 allocs/op=30.4
knot_notify base round=1 load=42.38 insn/op=74432373 p50=9741792 allocs/op=33408.0
knot_notify new round=1 load=42.38 insn/op=45114 p50=709 allocs/op=1.6
knot_notify base round=2 load=42.38 insn/op=74584919 p50=9586750 allocs/op=33408.0
knot_notify new round=2 load=42.38 insn/op=14560 p50=750 allocs/op=1.6
mob_lead_transfer base round=1 load=42.38 insn/op=38178058 p50=4803125 allocs/op=16705.2
mob_lead_transfer new round=1 load=42.38 insn/op=99874 p50=1625 allocs/op=1.8
mob_lead_transfer base round=2 load=42.38 insn/op=38138188 p50=4928542 allocs/op=16705.2
mob_lead_transfer new round=2 load=42.38 insn/op=67736 p50=1625 allocs/op=1.8
```

### 33.4 固定工作量基准，8000 个实体，每项 5 次，A/B/A/B

```text
conduit_ticks base round=1 load=25.87 insn/op=4333409 p50=0 allocs/op=1671.0
conduit_ticks new round=1 load=24.20 insn/op=-48260 p50=0 allocs/op=4.1
conduit_ticks base round=2 load=24.20 insn/op=4373356 p50=0 allocs/op=1671.0
conduit_ticks new round=2 load=24.20 insn/op=-19326 p50=0 allocs/op=4.1
conduit_refresh base round=1 load=24.20 insn/op=175386608 p50=24027791 allocs/op=66871.8
conduit_refresh new round=1 load=24.20 insn/op=815424 p50=4875 allocs/op=167.0
conduit_refresh base round=2 load=24.20 insn/op=176809302 p50=26772375 allocs/op=66871.8
conduit_refresh new round=2 load=24.20 insn/op=1166659 p50=3375 allocs/op=167.0
painting_place base round=1 load=24.20 insn/op=13743317863 p50=1446891833 allocs/op=6267423.6
painting_place new round=1 load=22.58 insn/op=-2768725 p50=95833 allocs/op=162.2
painting_place base round=2 load=22.58 insn/op=13712335208 p50=1459570625 allocs/op=6267423.6
painting_place new round=2 load=19.73 insn/op=-2809929 p50=101500 allocs/op=162.2
item_frame_survives base round=1 load=19.73 insn/op=315338567 p50=35009417 allocs/op=133346.0
item_frame_survives new round=1 load=19.73 insn/op=96321 p50=458 allocs/op=0.2
item_frame_survives base round=2 load=19.73 insn/op=315336772 p50=35077834 allocs/op=133346.0
item_frame_survives new round=2 load=19.73 insn/op=-92591 p50=417 allocs/op=0.2
knot_get base round=1 load=19.73 insn/op=174102001 p50=25017708 allocs/op=66706.0
knot_get new round=1 load=19.73 insn/op=263554 p50=167 allocs/op=0.6
knot_get base round=2 load=19.73 insn/op=175269045 p50=25273167 allocs/op=66706.0
knot_get new round=2 load=19.73 insn/op=432872 p50=125 allocs/op=0.6
lead_bind base round=1 load=19.73 insn/op=473242587 p50=41048333 allocs/op=133415.4
lead_bind new round=1 load=19.73 insn/op=-370556 p50=5583 allocs/op=5.8
lead_bind base round=2 load=19.73 insn/op=470505440 p50=40299584 allocs/op=133415.4
lead_bind new round=2 load=19.73 insn/op=-457047 p50=4708 allocs/op=5.8
knot_interact base round=1 load=19.73 insn/op=616370330 p50=75567750 allocs/op=266828.0
knot_interact new round=1 load=19.73 insn/op=263818 p50=15792 allocs/op=34.6
knot_interact base round=2 load=19.73 insn/op=619070255 p50=84862417 allocs/op=266828.0
knot_interact new round=2 load=19.73 insn/op=3651498 p50=16000 allocs/op=34.6
knot_notify base round=1 load=19.73 insn/op=323100649 p50=44888916 allocs/op=133412.0
knot_notify new round=1 load=19.73 insn/op=2639786 p50=3500 allocs/op=3.4
knot_notify base round=2 load=19.73 insn/op=324695029 p50=51948541 allocs/op=133412.0
knot_notify new round=2 load=21.19 insn/op=-1568104 p50=4417 allocs/op=3.4
mob_lead_transfer base round=1 load=21.19 insn/op=174642311 p50=24973125 allocs/op=66708.6
mob_lead_transfer new round=1 load=21.19 insn/op=-483057 p50=4500 allocs/op=5.0
mob_lead_transfer base round=2 load=21.19 insn/op=172182031 p50=24398417 allocs/op=66708.6
mob_lead_transfer new round=2 load=21.19 insn/op=-389992 p50=5250 allocs/op=5.0
```

### 33.5 改后版本单独做 2000 次（摊掉一次性的预热分配）

前 18 行 2000 个实体，后 18 行 8000 个实体。`knot_interact` 这一项基准没有清牛身上攒的 `LeashLink`
事件，做得越多候选克隆越贵，p50 比 20 次时高，指令也偏大；正式服每刻都会把事件取走。

```text
conduit_ticks new round=1 load=13.20 insn/op=1320 p50=0 allocs/op=0.1
conduit_ticks new round=2 load=13.20 insn/op=1306 p50=0 allocs/op=0.1
conduit_refresh new round=1 load=13.20 insn/op=49864 p50=1875 allocs/op=3.4
conduit_refresh new round=2 load=13.20 insn/op=49894 p50=1875 allocs/op=3.4
painting_place new round=1 load=13.20 insn/op=2295809 p50=89250 allocs/op=2.4
painting_place new round=2 load=13.20 insn/op=2298861 p50=93042 allocs/op=2.4
item_frame_survives new round=1 load=13.20 insn/op=10233 p50=375 allocs/op=0.0
item_frame_survives new round=2 load=13.20 insn/op=10166 p50=375 allocs/op=0.0
knot_get new round=1 load=13.20 insn/op=1792 p50=42 allocs/op=0.0
knot_get new round=2 load=13.20 insn/op=1742 p50=42 allocs/op=0.0
lead_bind new round=1 load=13.20 insn/op=43445 p50=1500 allocs/op=2.1
lead_bind new round=2 load=13.20 insn/op=43412 p50=1542 allocs/op=2.1
knot_interact new round=1 load=13.20 insn/op=446324 p50=28167 allocs/op=29.0
knot_interact new round=2 load=13.20 insn/op=447292 p50=28333 allocs/op=29.0
knot_notify new round=1 load=13.20 insn/op=18459 p50=667 allocs/op=1.0
knot_notify new round=2 load=13.20 insn/op=18361 p50=667 allocs/op=1.0
mob_lead_transfer new round=1 load=13.20 insn/op=41537 p50=1583 allocs/op=1.0
mob_lead_transfer new round=2 load=13.20 insn/op=41648 p50=1542 allocs/op=1.0
conduit_ticks new round=1 load=13.20 insn/op=1769 p50=0 allocs/op=0.1
conduit_ticks new round=2 load=13.20 insn/op=1778 p50=0 allocs/op=0.1
conduit_refresh new round=1 load=13.20 insn/op=70981 p50=2875 allocs/op=3.4
conduit_refresh new round=2 load=13.20 insn/op=70548 p50=2834 allocs/op=3.4
painting_place new round=1 load=13.20 insn/op=2484426 p50=97459 allocs/op=2.4
painting_place new round=2 load=13.20 insn/op=2480216 p50=96375 allocs/op=2.4
item_frame_survives new round=1 load=13.20 insn/op=11282 p50=458 allocs/op=0.0
item_frame_survives new round=2 load=13.20 insn/op=11117 p50=417 allocs/op=0.0
knot_get new round=1 load=13.20 insn/op=2345 p50=83 allocs/op=0.0
knot_get new round=2 load=12.78 insn/op=2808 p50=83 allocs/op=0.0
lead_bind new round=1 load=12.78 insn/op=93070 p50=4125 allocs/op=3.0
lead_bind new round=2 load=12.78 insn/op=93167 p50=3875 allocs/op=3.0
knot_interact new round=1 load=12.78 insn/op=585519 p50=35500 allocs/op=30.0
knot_interact new round=2 load=12.78 insn/op=585752 p50=35667 allocs/op=30.0
knot_notify new round=1 load=12.78 insn/op=62993 p50=2708 allocs/op=1.0
knot_notify new round=2 load=12.78 insn/op=62706 p50=2833 allocs/op=1.0
mob_lead_transfer new round=1 load=12.78 insn/op=87468 p50=3792 allocs/op=2.0
mob_lead_transfer new round=2 load=12.78 insn/op=86829 p50=3792 allocs/op=2.0
```

### 33.6 平常的刻（tick-bench，1500 刻，A/B/A/B）

```text
islands-8 base round=1 load=9.04 mean=5.0887 p50=3.3619 p95=13.5297 p99=28.0551 max=29.8936 | cpu 5.0738 | instructions=92363088 cycles=19943416 | allocations: total=11047288 per_tick=7364.9
islands-8 new round=1 load=8.65 mean=4.8792 p50=3.1848 p95=12.7549 p99=27.5613 max=30.2475 | cpu 4.8770 | instructions=92384676 cycles=19478460 | allocations: total=11035893 per_tick=7357.3
islands-8 base round=2 load=7.92 mean=4.8768 p50=3.1852 p95=13.1259 p99=27.4502 max=29.7980 | cpu 4.8749 | instructions=92371968 cycles=19478511 | allocations: total=11047826 per_tick=7365.2
islands-8 new round=2 load=7.10 mean=4.9848 p50=3.2902 p95=13.3564 p99=27.8233 max=29.3325 | cpu 4.9826 | instructions=92452841 cycles=19766433 | allocations: total=11040501 per_tick=7360.3
spread-16 base round=1 load=6.69 mean=0.5723 p50=0.2656 p95=2.9058 p99=3.1421 max=3.5219 | cpu 0.5720 | instructions=12835923 cycles=2265610 | allocations: total=602688 per_tick=401.8
spread-16 new round=1 load=6.39 mean=0.5769 p50=0.2654 p95=2.9487 p99=3.2219 max=3.5221 | cpu 0.5766 | instructions=12800472 cycles=2286226 | allocations: total=598520 per_tick=399.0
spread-16 base round=2 load=6.39 mean=0.5777 p50=0.2645 p95=2.9859 p99=3.2190 max=3.4434 | cpu 0.5774 | instructions=12821480 cycles=2292433 | allocations: total=590948 per_tick=394.0
spread-16 new round=2 load=6.39 mean=0.5750 p50=0.2644 p95=2.9375 p99=3.2093 max=3.3726 | cpu 0.5748 | instructions=12800106 cycles=2280948 | allocations: total=598428 per_tick=399.0
```

### 33.7 一致性的原文

```text
ENTITY ORACLE: 163 cases, 3513 steps, 0 mismatches
MOVE ORACLE: 116 cases, 0 mismatches
machine: 18 runs (1070 ticks), 6 beacon runs (1150 ticks), 6 conduit runs (455 ticks), 2 brush runs (260 ticks)
MACHINE RESULT: 0 mismatches
cache_diff 4000            合计：0 刻不一致（应为 0）
cache_diff 4000 immediate  合计：0 刻不一致（应为 0）
natural-spawn: 3173 cases, 0 mismatches
trade-oracle: 1916 cases (45 repriced by reputation), 0 mismatches
mob oracle: 237 mismatches            # --show 2000，和改前相同
PROBE RESULT 951/951 checks passed    # tools/probe.sh . 35800，正常关服，WORLD-DIR 通过
PROBE RESULT 951/951 checks passed    # PROBE_ISLANDS=default PROBE_ISLAND_THREADS=default，35810

## 34. 实体并行驱动读方块的测量（2026-12-05，分支 `perf-entity-driver-read`）

改动和一致性的证据见 [performance-optimizations.md 第 57 节](performance-optimizations.md)。这一节只记
命令和原始数字。机器同前（14 核，10P + 4E；实体线程自动落到 7 条），同机另有几个代理在编译和测试；
所有对照都是同一时间段里交替跑的，跨小节不要相减。版本：`game-base` / `base` = 起点 `84d7ff72c` 的
源码只加基准文件（`entity_phase_bench.rs`，用 `git archive` 导出后另起 `--target-dir` 构建），
`game-v2` / `new` = `362f95822`（实现在 `052f102eb`）。

### 34.1 命令

```bash
# 三个场景：mc-bamboo-game 的 release 测试二进制，每个版本拷一份后交替跑
cargo test --release -p mc-bamboo-game --lib --no-run
BENCH_SCENE=pasture BENCH_WARMUP=200 BENCH_TICKS=1000 BENCH_ENTITY_THREADS=7 [BENCH_SERVER_DEFAULTS=1] \
  <mc_bamboo_game 测试二进制> entity_driver_scenes --ignored --nocapture --test-threads 1
# tower 同上；chase 用 BENCH_WARMUP=50 BENCH_TICKS=400（800 刻以后僵尸全围到玩家身边，不再寻路）
# BENCH_ENTITY_THREADS 不给时用 recommended_entity_threads()，0 = 精确驱动

# mob_stress（方块层，测试地形，不经过 ChunkStore；只看有没有回归）
MOB_STRESS_SCENE=pasture-500,chase-obstacles,tower-3x3 MOB_STRESS_THREADS=7 /usr/bin/time -l \
  <mc_bamboo_blocks 测试二进制> mob_stress --ignored --nocapture --test-threads 1

# 整服：打出 bench scenario ready 后连假玩家，结束后给服务端发 SIGINT，取 instructions retired / cycles elapsed
BAMBOO_PROFILE=5 /usr/bin/time -l bamboo-loadtest serve --addr 127.0.0.1:<端口> --scenario genload-heavy \
  --max-players 500 --view-distance 8 --server-defaults
bamboo-loadtest --addr 127.0.0.1:<端口> --duration <45|150> --ramp 1 --bots 1 --pattern stand --layout cluster
# islands-4：服务端 --scenario islands-4，客户端 --duration 45 --ramp 1 --scenario islands-4
```

`entity_driver_scenes` 的输出行：`alive` 是测完还活着的实体数，`spread` 是它们离场景中心的平均水平距离
（两个版本必须相同，不同就说明行为变了）；`insn/tick`、`cyc/tick` 是计时窗口里整个进程（世界线程加
工作线程）的指令 / 周期除以刻数，取自 `proc_pid_rusage`；三组 p50 / p95 是实体阶段整段、算阶段、落地阶段
每刻的毫秒数。`--server-defaults` 启动行里能看到 `entity_threads=7, max_entity_collisions=8,
mob_throttle_distance=32, mob_sleep_distance=64`。

### 34.2 读了多少次、读方块占多少

临时插桩（不提交）：在只读视图每个要查区块表的入口记「这条线程上一次读的是不是同一个区块」，
7 线程，pasture / tower 预热 200 + 1000 刻，chase 预热 50 + 600 刻。`same_chunk_any` 是和这条线程上一次
任何一类读同区块的比例，`same_chunk_kind` 是和上一次同类读同区块的比例：

```text
READ-STATS scene=pasture-500 threads=7 kind=block per_tick=72023 same_chunk_any=91.14% same_chunk_kind=91.14% same_section=91.14%
READ-STATS scene=pasture-500 threads=7 kind=section_collision per_tick=0 same_chunk_any=0.00% same_chunk_kind=0.00%
READ-STATS scene=pasture-500 threads=7 kind=safe_neighbor per_tick=5 same_chunk_any=39.10% same_chunk_kind=4.31%
READ-STATS scene=pasture-500 threads=7 kind=light per_tick=1 same_chunk_any=100.00% same_chunk_kind=61.03%
READ-STATS scene=pasture-500 threads=7 kind=height per_tick=0 same_chunk_any=0.00% same_chunk_kind=0.00%
READ-STATS scene=tower-3x3 threads=7 kind=block per_tick=84476 same_chunk_any=79.33% same_chunk_kind=79.33% same_section=79.33%
READ-STATS scene=tower-3x3 threads=7 kind=section_collision per_tick=0 same_chunk_any=0.00% same_chunk_kind=0.00%
READ-STATS scene=tower-3x3 threads=7 kind=safe_neighbor per_tick=3 same_chunk_any=100.00% same_chunk_kind=100.00%
READ-STATS scene=tower-3x3 threads=7 kind=light per_tick=1 same_chunk_any=100.00% same_chunk_kind=100.00%
READ-STATS scene=tower-3x3 threads=7 kind=height per_tick=0 same_chunk_any=0.00% same_chunk_kind=0.00%
READ-STATS scene=chase-obstacles threads=7 kind=block per_tick=37217 same_chunk_any=94.51% same_chunk_kind=94.55% same_section=94.55%
READ-STATS scene=chase-obstacles threads=7 kind=section_collision per_tick=0 same_chunk_any=0.00% same_chunk_kind=0.00%
READ-STATS scene=chase-obstacles threads=7 kind=safe_neighbor per_tick=36 same_chunk_any=48.94% same_chunk_kind=29.29%
READ-STATS scene=chase-obstacles threads=7 kind=light per_tick=401 same_chunk_any=99.38% same_chunk_kind=76.68%
READ-STATS scene=chase-obstacles threads=7 kind=height per_tick=0 same_chunk_any=0.00% same_chunk_kind=0.00%
```

「每次读两遍」（`block_state` 里把同一次读做两遍，结果不变），和基点交替两轮：

```text
game-base round=1 load=43.78 scene=pasture-500 threads=7 alive=500 spread=19.0 insn/tick=31699509 cyc/tick=9136934 entity p50=0.579ms p95=1.397ms compute p50=0.432ms p95=1.077ms commit p50=0.142ms p95=0.281ms
game-double round=1 load=43.78 scene=pasture-500 threads=7 alive=500 spread=19.0 insn/tick=39891150 cyc/tick=11263655 entity p50=0.862ms p95=2.060ms compute p50=0.678ms p95=1.577ms commit p50=0.185ms p95=0.552ms
game-base round=2 load=43.40 scene=pasture-500 threads=7 alive=500 spread=19.0 insn/tick=31530705 cyc/tick=9968626 entity p50=0.840ms p95=1.774ms compute p50=0.652ms p95=1.395ms commit p50=0.177ms p95=0.448ms
game-double round=2 load=43.40 scene=pasture-500 threads=7 alive=500 spread=19.0 insn/tick=39820731 cyc/tick=11002790 entity p50=0.772ms p95=1.219ms compute p50=0.604ms p95=0.976ms commit p50=0.167ms p95=0.249ms
game-base round=1 load=43.40 scene=tower-3x3 threads=7 alive=350 spread=7.2 insn/tick=59413562 cyc/tick=19848114 entity p50=1.739ms p95=2.238ms compute p50=0.922ms p95=1.307ms commit p50=0.811ms p95=0.936ms
game-double round=1 load=40.88 scene=tower-3x3 threads=7 alive=350 spread=7.2 insn/tick=69335484 cyc/tick=21793163 entity p50=1.840ms p95=2.789ms compute p50=1.017ms p95=1.690ms commit p50=0.814ms p95=0.993ms
game-base round=2 load=40.88 scene=tower-3x3 threads=7 alive=350 spread=7.2 insn/tick=59511549 cyc/tick=20005249 entity p50=1.723ms p95=2.271ms compute p50=0.905ms p95=1.325ms commit p50=0.806ms p95=0.953ms
game-double round=2 load=38.49 scene=tower-3x3 threads=7 alive=350 spread=7.2 insn/tick=69212680 cyc/tick=21508383 entity p50=1.874ms p95=3.098ms compute p50=1.054ms p95=1.865ms commit p50=0.818ms p95=1.288ms
game-base round=1 load=38.49 scene=chase-obstacles threads=7 alive=200 spread=12.7 insn/tick=25207508 cyc/tick=6973980 entity p50=0.631ms p95=1.163ms compute p50=0.554ms p95=1.035ms commit p50=0.074ms p95=0.171ms
game-double round=1 load=38.49 scene=chase-obstacles threads=7 alive=200 spread=12.7 insn/tick=29674115 cyc/tick=7619317 entity p50=0.641ms p95=1.052ms compute p50=0.567ms p95=0.964ms commit p50=0.070ms p95=0.116ms
game-base round=2 load=38.49 scene=chase-obstacles threads=7 alive=200 spread=12.7 insn/tick=25124064 cyc/tick=5976539 entity p50=0.477ms p95=0.763ms compute p50=0.409ms p95=0.688ms commit p50=0.067ms p95=0.093ms
game-double round=2 load=38.49 scene=chase-obstacles threads=7 alive=200 spread=12.7 insn/tick=29694323 cyc/tick=7251428 entity p50=0.704ms p95=1.910ms compute p50=0.591ms p95=1.523ms commit p50=0.079ms p95=0.270ms
```

### 34.3 交替对照的原始行

官方逐位一致的配置，7 线程，三轮：

```text
game-base round=1 load=15.06 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 insn/tick=31537107 cyc/tick=9120221 entity p50=0.544ms p95=0.947ms compute p50=0.419ms p95=0.761ms commit p50=0.128ms p95=0.206ms
game-v2 round=1 load=15.06 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 insn/tick=27968867 cyc/tick=7408255 entity p50=0.466ms p95=0.506ms compute p50=0.340ms p95=0.366ms commit p50=0.126ms p95=0.147ms
game-base round=2 load=15.06 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 insn/tick=31520119 cyc/tick=8480605 entity p50=0.522ms p95=0.572ms compute p50=0.396ms p95=0.426ms commit p50=0.127ms p95=0.158ms
game-v2 round=2 load=15.06 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 insn/tick=28473119 cyc/tick=8815626 entity p50=0.580ms p95=0.711ms compute p50=0.431ms p95=0.537ms commit p50=0.143ms p95=0.195ms
game-base round=3 load=15.06 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 insn/tick=31377712 cyc/tick=8535971 entity p50=0.550ms p95=0.642ms compute p50=0.406ms p95=0.488ms commit p50=0.143ms p95=0.181ms
game-v2 round=3 load=15.06 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 insn/tick=28000142 cyc/tick=7809102 entity p50=0.502ms p95=0.583ms compute p50=0.363ms p95=0.418ms commit p50=0.136ms p95=0.178ms
game-base round=1 load=15.06 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 insn/tick=59489543 cyc/tick=17463230 entity p50=1.397ms p95=1.717ms compute p50=0.683ms p95=0.894ms commit p50=0.714ms p95=0.853ms
game-v2 round=1 load=14.89 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 insn/tick=56057485 cyc/tick=16196480 entity p50=1.334ms p95=1.540ms compute p50=0.627ms p95=0.746ms commit p50=0.703ms p95=0.820ms
game-base round=2 load=14.89 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 insn/tick=59535744 cyc/tick=18490037 entity p50=1.469ms p95=1.820ms compute p50=0.725ms p95=0.971ms commit p50=0.741ms p95=0.867ms
game-v2 round=2 load=14.34 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 insn/tick=56062231 cyc/tick=16394153 entity p50=1.346ms p95=1.497ms compute p50=0.639ms p95=0.727ms commit p50=0.705ms p95=0.789ms
game-base round=3 load=14.34 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 insn/tick=59456004 cyc/tick=17001093 entity p50=1.363ms p95=1.486ms compute p50=0.666ms p95=0.722ms commit p50=0.693ms p95=0.790ms
game-v2 round=3 load=14.34 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 insn/tick=56078817 cyc/tick=16112809 entity p50=1.313ms p95=1.445ms compute p50=0.620ms p95=0.685ms commit p50=0.691ms p95=0.785ms
game-base round=1 load=13.83 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25122900 cyc/tick=5412086 entity p50=0.433ms p95=0.655ms compute p50=0.372ms p95=0.590ms commit p50=0.063ms p95=0.091ms
game-v2 round=1 load=13.83 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23320727 cyc/tick=5253157 entity p50=0.423ms p95=0.689ms compute p50=0.362ms p95=0.612ms commit p50=0.064ms p95=0.089ms
game-base round=2 load=13.83 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25198704 cyc/tick=5729667 entity p50=0.452ms p95=0.674ms compute p50=0.387ms p95=0.599ms commit p50=0.061ms p95=0.097ms
game-v2 round=2 load=13.83 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23322274 cyc/tick=5584044 entity p50=0.465ms p95=0.705ms compute p50=0.393ms p95=0.651ms commit p50=0.062ms p95=0.097ms
game-base round=3 load=13.83 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25109841 cyc/tick=5840320 entity p50=0.462ms p95=0.678ms compute p50=0.397ms p95=0.617ms commit p50=0.063ms p95=0.087ms
game-v2 round=3 load=13.83 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23330560 cyc/tick=5639958 entity p50=0.492ms p95=0.757ms compute p50=0.419ms p95=0.687ms commit p50=0.068ms p95=0.100ms
```

`BENCH_SERVER_DEFAULTS=1`（`bamboo.toml` 缺省的生物配置），7 线程，三轮：

```text
game-base round=1 load=18.48 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 insn/tick=32165164 cyc/tick=8943627 entity p50=0.594ms p95=0.776ms compute p50=0.463ms p95=0.582ms commit p50=0.133ms p95=0.188ms
game-v2 round=1 load=18.48 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 insn/tick=28748315 cyc/tick=7493092 entity p50=0.517ms p95=0.585ms compute p50=0.389ms p95=0.432ms commit p50=0.129ms p95=0.162ms
game-base round=2 load=18.48 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 insn/tick=32092235 cyc/tick=8844801 entity p50=0.603ms p95=0.829ms compute p50=0.464ms p95=0.634ms commit p50=0.139ms p95=0.204ms
game-v2 round=2 load=18.48 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 insn/tick=28670911 cyc/tick=7862472 entity p50=0.548ms p95=0.674ms compute p50=0.412ms p95=0.522ms commit p50=0.134ms p95=0.172ms
game-base round=3 load=18.20 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 insn/tick=32076919 cyc/tick=8542574 entity p50=0.568ms p95=0.728ms compute p50=0.437ms p95=0.561ms commit p50=0.129ms p95=0.184ms
game-v2 round=3 load=18.20 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 insn/tick=28637944 cyc/tick=7450145 entity p50=0.513ms p95=0.587ms compute p50=0.384ms p95=0.429ms commit p50=0.131ms p95=0.167ms
game-base round=1 load=18.20 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 insn/tick=32489790 cyc/tick=9427514 entity p50=0.646ms p95=0.699ms compute p50=0.452ms p95=0.486ms commit p50=0.195ms p95=0.225ms
game-v2 round=1 load=18.20 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 insn/tick=29522190 cyc/tick=8594885 entity p50=0.610ms p95=0.654ms compute p50=0.413ms p95=0.441ms commit p50=0.194ms p95=0.226ms
game-base round=2 load=18.20 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 insn/tick=32370072 cyc/tick=9181592 entity p50=0.630ms p95=0.676ms compute p50=0.445ms p95=0.477ms commit p50=0.183ms p95=0.212ms
game-v2 round=2 load=18.20 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 insn/tick=29555044 cyc/tick=8572312 entity p50=0.609ms p95=0.672ms compute p50=0.415ms p95=0.453ms commit p50=0.194ms p95=0.234ms
game-base round=3 load=17.22 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 insn/tick=32238730 cyc/tick=8935076 entity p50=0.630ms p95=0.691ms compute p50=0.434ms p95=0.474ms commit p50=0.195ms p95=0.232ms
game-v2 round=3 load=17.22 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 insn/tick=29553473 cyc/tick=8795495 entity p50=0.618ms p95=0.673ms compute p50=0.425ms p95=0.460ms commit p50=0.190ms p95=0.227ms
game-base round=1 load=17.22 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 insn/tick=21918374 cyc/tick=5687136 entity p50=0.469ms p95=0.701ms compute p50=0.404ms p95=0.635ms commit p50=0.063ms p95=0.095ms
game-v2 round=1 load=17.22 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 insn/tick=20163479 cyc/tick=5067164 entity p50=0.448ms p95=0.673ms compute p50=0.389ms p95=0.608ms commit p50=0.064ms p95=0.093ms
game-base round=2 load=17.22 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 insn/tick=21868485 cyc/tick=5307378 entity p50=0.445ms p95=0.652ms compute p50=0.377ms p95=0.597ms commit p50=0.063ms p95=0.088ms
game-v2 round=2 load=17.22 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 insn/tick=20312614 cyc/tick=5198601 entity p50=0.433ms p95=0.664ms compute p50=0.369ms p95=0.605ms commit p50=0.063ms p95=0.092ms
game-base round=3 load=17.22 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 insn/tick=21907178 cyc/tick=5371624 entity p50=0.451ms p95=0.674ms compute p50=0.382ms p95=0.612ms commit p50=0.065ms p95=0.092ms
game-v2 round=3 load=17.22 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 insn/tick=20174534 cyc/tick=5163332 entity p50=0.449ms p95=0.677ms compute p50=0.380ms p95=0.600ms commit p50=0.064ms p95=0.095ms
```

`chase-obstacles` 单独八轮（官方配置）：

```text
game-base round=1 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25122339 cyc/tick=5853930 entity p50=0.455ms p95=0.692ms compute p50=0.391ms p95=0.627ms commit p50=0.064ms p95=0.096ms
game-v2 round=1 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23577932 cyc/tick=6071872 entity p50=0.481ms p95=0.789ms compute p50=0.407ms p95=0.717ms commit p50=0.071ms p95=0.098ms
game-base round=2 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25138902 cyc/tick=6102242 entity p50=0.483ms p95=0.732ms compute p50=0.411ms p95=0.667ms commit p50=0.066ms p95=0.101ms
game-v2 round=2 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23479168 cyc/tick=5554826 entity p50=0.441ms p95=0.687ms compute p50=0.376ms p95=0.606ms commit p50=0.068ms p95=0.092ms
game-base round=3 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25121863 cyc/tick=5878761 entity p50=0.452ms p95=0.687ms compute p50=0.391ms p95=0.617ms commit p50=0.062ms p95=0.097ms
game-v2 round=3 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23309414 cyc/tick=5520982 entity p50=0.455ms p95=0.697ms compute p50=0.381ms p95=0.615ms commit p50=0.067ms p95=0.106ms
game-base round=4 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25135290 cyc/tick=6229043 entity p50=0.508ms p95=0.812ms compute p50=0.429ms p95=0.738ms commit p50=0.069ms p95=0.098ms
game-v2 round=4 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23320067 cyc/tick=5442495 entity p50=0.460ms p95=0.723ms compute p50=0.388ms p95=0.635ms commit p50=0.067ms p95=0.097ms
game-base round=5 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25193963 cyc/tick=6308750 entity p50=0.503ms p95=0.802ms compute p50=0.429ms p95=0.688ms commit p50=0.072ms p95=0.100ms
game-v2 round=5 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23339255 cyc/tick=5614296 entity p50=0.474ms p95=0.760ms compute p50=0.405ms p95=0.672ms commit p50=0.069ms p95=0.099ms
game-base round=6 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25203741 cyc/tick=6072928 entity p50=0.475ms p95=0.756ms compute p50=0.408ms p95=0.688ms commit p50=0.067ms p95=0.096ms
game-v2 round=6 load=11.65 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23330556 cyc/tick=5270750 entity p50=0.429ms p95=0.648ms compute p50=0.367ms p95=0.580ms commit p50=0.065ms p95=0.088ms
game-base round=7 load=11.35 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25131538 cyc/tick=5867698 entity p50=0.465ms p95=0.745ms compute p50=0.400ms p95=0.671ms commit p50=0.067ms p95=0.098ms
game-v2 round=7 load=11.35 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23324781 cyc/tick=5648845 entity p50=0.467ms p95=0.689ms compute p50=0.396ms p95=0.619ms commit p50=0.069ms p95=0.101ms
game-base round=8 load=11.35 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=25187274 cyc/tick=6074127 entity p50=0.493ms p95=0.754ms compute p50=0.418ms p95=0.681ms commit p50=0.068ms p95=0.099ms
game-v2 round=8 load=11.35 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 insn/tick=23349263 cyc/tick=5971350 entity p50=0.514ms p95=0.805ms compute p50=0.441ms p95=0.734ms commit p50=0.072ms p95=0.101ms
```

官方配置在负载 55–66 时的一组（指令数和上面相同，毫秒数跟着负载漂）：

```text
game-base round=1 load=59.98 scene=pasture-500 threads=7 alive=500 spread=19.0 insn/tick=31592198 cyc/tick=12120065 entity p50=1.756ms p95=3.812ms compute p50=1.268ms p95=3.010ms commit p50=0.478ms p95=0.819ms
game-v2 round=1 load=59.98 scene=pasture-500 threads=7 alive=500 spread=19.0 insn/tick=28098882 cyc/tick=10079247 entity p50=1.482ms p95=3.136ms compute p50=1.041ms p95=2.383ms commit p50=0.458ms p95=0.782ms
game-base round=2 load=66.30 scene=pasture-500 threads=7 alive=500 spread=19.0 insn/tick=31458086 cyc/tick=11469509 entity p50=1.579ms p95=2.859ms compute p50=1.131ms p95=2.261ms commit p50=0.456ms p95=0.683ms
game-v2 round=2 load=66.30 scene=pasture-500 threads=7 alive=500 spread=19.0 insn/tick=28020734 cyc/tick=9883097 entity p50=1.355ms p95=2.932ms compute p50=0.967ms p95=2.321ms commit p50=0.320ms p95=0.823ms
game-base round=3 load=63.88 scene=pasture-500 threads=7 alive=500 spread=19.0 insn/tick=31545255 cyc/tick=9584012 entity p50=0.682ms p95=1.234ms compute p50=0.548ms p95=0.997ms commit p50=0.137ms p95=0.241ms
game-v2 round=3 load=63.88 scene=pasture-500 threads=7 alive=500 spread=19.0 insn/tick=27955844 cyc/tick=7598462 entity p50=0.537ms p95=0.815ms compute p50=0.401ms p95=0.642ms commit p50=0.132ms p95=0.184ms
game-base round=1 load=63.88 scene=tower-3x3 threads=7 alive=350 spread=7.2 insn/tick=59558064 cyc/tick=18041900 entity p50=1.418ms p95=1.576ms compute p50=0.709ms p95=0.803ms commit p50=0.707ms p95=0.802ms
game-v2 round=1 load=63.88 scene=tower-3x3 threads=7 alive=350 spread=7.2 insn/tick=56117835 cyc/tick=16300047 entity p50=1.335ms p95=1.629ms compute p50=0.628ms p95=0.830ms commit p50=0.707ms p95=0.818ms
game-base round=2 load=59.24 scene=tower-3x3 threads=7 alive=350 spread=7.2 insn/tick=59576617 cyc/tick=18706170 entity p50=1.460ms p95=1.640ms compute p50=0.739ms p95=0.854ms commit p50=0.718ms p95=0.809ms
game-v2 round=2 load=59.24 scene=tower-3x3 threads=7 alive=350 spread=7.2 insn/tick=56072106 cyc/tick=16156459 entity p50=1.328ms p95=1.532ms compute p50=0.622ms p95=0.762ms commit p50=0.706ms p95=0.796ms
game-base round=3 load=59.24 scene=tower-3x3 threads=7 alive=350 spread=7.2 insn/tick=59454428 cyc/tick=17537090 entity p50=1.409ms p95=1.777ms compute p50=0.688ms p95=0.937ms commit p50=0.723ms p95=0.852ms
game-v2 round=3 load=55.22 scene=tower-3x3 threads=7 alive=350 spread=7.2 insn/tick=56106340 cyc/tick=16188114 entity p50=1.332ms p95=1.622ms compute p50=0.623ms p95=0.793ms commit p50=0.707ms p95=0.832ms
game-base round=1 load=55.22 scene=chase-obstacles threads=7 alive=200 spread=12.7 insn/tick=25135886 cyc/tick=6010929 entity p50=0.474ms p95=0.737ms compute p50=0.402ms p95=0.655ms commit p50=0.069ms p95=0.091ms
game-v2 round=1 load=55.22 scene=chase-obstacles threads=7 alive=200 spread=12.7 insn/tick=23329788 cyc/tick=5413256 entity p50=0.444ms p95=0.902ms compute p50=0.376ms p95=0.830ms commit p50=0.065ms p95=0.097ms
game-base round=2 load=55.22 scene=chase-obstacles threads=7 alive=200 spread=12.7 insn/tick=25176339 cyc/tick=6007250 entity p50=0.467ms p95=0.702ms compute p50=0.403ms p95=0.633ms commit p50=0.062ms p95=0.094ms
game-v2 round=2 load=55.22 scene=chase-obstacles threads=7 alive=200 spread=12.7 insn/tick=23361538 cyc/tick=5380654 entity p50=0.447ms p95=0.679ms compute p50=0.383ms p95=0.609ms commit p50=0.065ms p95=0.085ms
game-base round=3 load=55.22 scene=chase-obstacles threads=7 alive=200 spread=12.7 insn/tick=25129569 cyc/tick=5861919 entity p50=0.464ms p95=0.725ms compute p50=0.398ms p95=0.647ms commit p50=0.063ms p95=0.084ms
game-v2 round=3 load=55.22 scene=chase-obstacles threads=7 alive=200 spread=12.7 insn/tick=23318759 cyc/tick=5362176 entity p50=0.443ms p95=0.673ms compute p50=0.378ms p95=0.607ms commit p50=0.065ms p95=0.087ms
```

别的线程数（0 = 精确驱动、2、4；`game-v1` 是同一份实现在补 `ParallelBlockView` 的空覆盖之前的构建，
读路径相同）。精确驱动不走这次改的路径；`tower-3x3` 精确驱动自己两次就差 3.6%，不拿来比：

```text
game-base round=1 load=56.24 scene=pasture-500 threads=0 alive=500 spread=18.7 insn/tick=32070720 cyc/tick=8373114 compute p50=1.993ms p95=7.231ms commit p50=0.000ms p95=0.000ms
game-v1 round=1 load=54.78 scene=pasture-500 threads=0 alive=500 spread=18.7 insn/tick=32371084 cyc/tick=8120511 compute p50=1.939ms p95=5.408ms commit p50=0.000ms p95=0.000ms
game-base round=2 load=56.72 scene=pasture-500 threads=0 alive=500 spread=18.7 insn/tick=32069321 cyc/tick=8748717 compute p50=2.095ms p95=16.395ms commit p50=0.000ms p95=0.000ms
game-v1 round=2 load=56.42 scene=pasture-500 threads=0 alive=500 spread=18.7 insn/tick=32072672 cyc/tick=8284166 compute p50=1.999ms p95=9.495ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=56.63 scene=tower-3x3 threads=0 alive=350 spread=7.2 insn/tick=638618412 cyc/tick=164340951 compute p50=41.721ms p95=46.983ms commit p50=0.000ms p95=0.000ms
game-v1 round=1 load=44.59 scene=tower-3x3 threads=0 alive=350 spread=7.2 insn/tick=661883178 cyc/tick=182420048 compute p50=45.970ms p95=122.800ms commit p50=0.000ms p95=0.000ms
game-base round=2 load=37.29 scene=tower-3x3 threads=0 alive=350 spread=7.2 insn/tick=639324537 cyc/tick=185269909 compute p50=49.183ms p95=123.784ms commit p50=0.000ms p95=0.000ms
game-v1 round=2 load=39.90 scene=tower-3x3 threads=0 alive=350 spread=7.2 insn/tick=641994967 cyc/tick=191329777 compute p50=51.547ms p95=114.246ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=38.26 scene=chase-obstacles threads=0 alive=199 spread=44.9 insn/tick=12917561 cyc/tick=2677800 compute p50=0.636ms p95=0.926ms commit p50=0.000ms p95=0.000ms
game-v1 round=1 load=38.26 scene=chase-obstacles threads=0 alive=199 spread=44.9 insn/tick=12805451 cyc/tick=2714107 compute p50=0.665ms p95=0.929ms commit p50=0.000ms p95=0.000ms
game-base round=2 load=38.26 scene=chase-obstacles threads=0 alive=199 spread=44.9 insn/tick=12807943 cyc/tick=2661530 compute p50=0.632ms p95=0.913ms commit p50=0.000ms p95=0.000ms
game-v1 round=2 load=38.26 scene=chase-obstacles threads=0 alive=199 spread=44.9 insn/tick=12826013 cyc/tick=2644499 compute p50=0.638ms p95=0.895ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=38.26 scene=pasture-500 threads=2 alive=500 spread=19.0 insn/tick=31168531 cyc/tick=7597763 compute p50=0.942ms p95=1.054ms commit p50=0.145ms p95=0.196ms
game-v1 round=1 load=38.26 scene=pasture-500 threads=2 alive=500 spread=19.0 insn/tick=27788405 cyc/tick=7037860 compute p50=0.871ms p95=0.932ms commit p50=0.126ms p95=0.174ms
game-base round=2 load=38.26 scene=pasture-500 threads=2 alive=500 spread=19.0 insn/tick=31184203 cyc/tick=7504445 compute p50=0.931ms p95=1.020ms commit p50=0.135ms p95=0.180ms
game-v1 round=2 load=35.91 scene=pasture-500 threads=2 alive=500 spread=19.0 insn/tick=27781108 cyc/tick=6765245 compute p50=0.832ms p95=0.929ms commit p50=0.132ms p95=0.185ms
game-base round=1 load=35.91 scene=tower-3x3 threads=2 alive=350 spread=7.1 insn/tick=58689539 cyc/tick=18991774 compute p50=2.334ms p95=3.246ms commit p50=0.822ms p95=0.971ms
game-v1 round=1 load=35.91 scene=tower-3x3 threads=2 alive=350 spread=7.1 insn/tick=55315087 cyc/tick=17153686 compute p50=2.079ms p95=2.548ms commit p50=0.765ms p95=0.881ms
game-base round=2 load=35.91 scene=tower-3x3 threads=2 alive=350 spread=7.1 insn/tick=58587332 cyc/tick=18726471 compute p50=2.301ms p95=3.368ms commit p50=0.801ms p95=3.158ms
game-v1 round=2 load=33.84 scene=tower-3x3 threads=2 alive=350 spread=7.1 insn/tick=55272125 cyc/tick=13684180 compute p50=1.477ms p95=2.108ms commit p50=0.638ms p95=0.732ms
game-base round=1 load=33.84 scene=chase-obstacles threads=2 alive=200 spread=12.7 insn/tick=24912856 cyc/tick=4968025 compute p50=0.648ms p95=0.950ms commit p50=0.050ms p95=0.079ms
game-v1 round=1 load=33.84 scene=chase-obstacles threads=2 alive=200 spread=12.7 insn/tick=23121761 cyc/tick=4633474 compute p50=0.600ms p95=0.908ms commit p50=0.050ms p95=0.072ms
game-base round=2 load=33.84 scene=chase-obstacles threads=2 alive=200 spread=12.7 insn/tick=24910937 cyc/tick=5005838 compute p50=0.657ms p95=0.956ms commit p50=0.051ms p95=0.078ms
game-v1 round=2 load=33.84 scene=chase-obstacles threads=2 alive=200 spread=12.7 insn/tick=23128724 cyc/tick=4960440 compute p50=0.642ms p95=0.944ms commit p50=0.059ms p95=0.091ms
game-base round=1 load=33.84 scene=pasture-500 threads=4 alive=500 spread=19.0 insn/tick=31360217 cyc/tick=8202535 compute p50=0.554ms p95=0.623ms commit p50=0.133ms p95=0.179ms
game-v1 round=1 load=31.69 scene=pasture-500 threads=4 alive=500 spread=19.0 insn/tick=27896106 cyc/tick=7098164 compute p50=0.478ms p95=0.558ms commit p50=0.137ms p95=0.181ms
game-base round=2 load=31.69 scene=pasture-500 threads=4 alive=500 spread=19.0 insn/tick=31348848 cyc/tick=8512251 compute p50=0.569ms p95=1.191ms commit p50=0.150ms p95=0.300ms
game-v1 round=2 load=31.69 scene=pasture-500 threads=4 alive=500 spread=19.0 insn/tick=27898282 cyc/tick=7896191 compute p50=0.534ms p95=0.629ms commit p50=0.138ms p95=0.192ms
game-base round=1 load=31.69 scene=tower-3x3 threads=4 alive=350 spread=7.1 insn/tick=59283429 cyc/tick=16479339 compute p50=0.972ms p95=1.099ms commit p50=0.671ms p95=0.791ms
game-v1 round=1 load=31.69 scene=tower-3x3 threads=4 alive=350 spread=7.1 insn/tick=55712681 cyc/tick=14884848 compute p50=0.866ms p95=0.962ms commit p50=0.654ms p95=0.781ms
game-base round=2 load=31.69 scene=tower-3x3 threads=4 alive=350 spread=7.1 insn/tick=59203899 cyc/tick=15995124 compute p50=0.943ms p95=1.074ms commit p50=0.650ms p95=0.779ms
game-v1 round=2 load=30.11 scene=tower-3x3 threads=4 alive=350 spread=7.1 insn/tick=55754907 cyc/tick=14935687 compute p50=0.864ms p95=0.952ms commit p50=0.686ms p95=0.796ms
game-base round=1 load=30.11 scene=chase-obstacles threads=4 alive=200 spread=12.7 insn/tick=25036520 cyc/tick=5656530 compute p50=0.476ms p95=0.742ms commit p50=0.068ms p95=0.101ms
game-v1 round=1 load=30.11 scene=chase-obstacles threads=4 alive=200 spread=12.7 insn/tick=23218497 cyc/tick=5047825 compute p50=0.426ms p95=0.697ms commit p50=0.060ms p95=0.094ms
game-base round=2 load=30.11 scene=chase-obstacles threads=4 alive=200 spread=12.7 insn/tick=25065968 cyc/tick=5586412 compute p50=0.456ms p95=0.743ms commit p50=0.066ms p95=0.094ms
game-v1 round=2 load=30.11 scene=chase-obstacles threads=4 alive=200 spread=12.7 insn/tick=23265815 cyc/tick=5045097 compute p50=0.419ms p95=0.678ms commit p50=0.063ms p95=0.091ms
```

合进 `origin/main` `991b4e85a` 以后（`game-base` = 这个 main 的源码只加基准文件，`game-v2` = 合并提交
`bcae00824`），官方配置三轮：

```text
game-base round=1 load=14.86 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=30165801 cyc/tick=12397553 entity p50=2.185ms p95=3.450ms compute p50=1.694ms p95=2.858ms commit p50=0.464ms p95=0.697ms
game-v2 round=1 load=14.86 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27531876 cyc/tick=7313661 entity p50=0.458ms p95=0.532ms compute p50=0.338ms p95=0.373ms commit p50=0.122ms p95=0.165ms
game-base round=2 load=13.91 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=30304892 cyc/tick=8054168 entity p50=0.490ms p95=0.561ms compute p50=0.366ms p95=0.403ms commit p50=0.132ms p95=0.161ms
game-v2 round=2 load=13.91 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27519992 cyc/tick=7890895 entity p50=0.486ms p95=0.570ms compute p50=0.358ms p95=0.413ms commit p50=0.127ms p95=0.162ms
game-base round=3 load=13.91 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=30231115 cyc/tick=7981707 entity p50=0.488ms p95=0.570ms compute p50=0.362ms p95=0.409ms commit p50=0.131ms p95=0.167ms
game-v2 round=3 load=13.91 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27522875 cyc/tick=7148910 entity p50=0.460ms p95=0.508ms compute p50=0.335ms p95=0.359ms commit p50=0.123ms p95=0.161ms
game-base round=1 load=13.91 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=58069341 cyc/tick=16131164 entity p50=1.280ms p95=1.337ms compute p50=0.632ms p95=0.675ms commit p50=0.646ms p95=0.680ms
game-v2 round=1 load=13.91 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55368938 cyc/tick=15708868 entity p50=1.259ms p95=1.330ms compute p50=0.612ms p95=0.654ms commit p50=0.645ms p95=0.698ms
game-base round=2 load=12.96 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=58066400 cyc/tick=16032888 entity p50=1.280ms p95=1.357ms compute p50=0.629ms p95=0.668ms commit p50=0.651ms p95=0.706ms
game-v2 round=2 load=12.96 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55237410 cyc/tick=19698970 entity p50=2.243ms p95=6.760ms compute p50=1.339ms p95=4.386ms commit p50=0.851ms p95=2.262ms
game-base round=3 load=16.64 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=57748829 cyc/tick=24152939 entity p50=4.877ms p95=8.178ms compute p50=2.935ms p95=5.106ms commit p50=1.918ms p95=2.790ms
game-v2 round=3 load=21.40 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55265149 cyc/tick=18295935 entity p50=1.368ms p95=5.774ms compute p50=0.664ms p95=3.776ms commit p50=0.710ms p95=2.107ms
game-base round=1 load=21.28 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=24600949 cyc/tick=5385627 entity p50=0.434ms p95=0.648ms compute p50=0.370ms p95=0.592ms commit p50=0.065ms p95=0.090ms
game-v2 round=1 load=21.28 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23091581 cyc/tick=4985834 entity p50=0.416ms p95=0.647ms compute p50=0.357ms p95=0.586ms commit p50=0.061ms p95=0.080ms
game-base round=2 load=21.28 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=24600636 cyc/tick=5473609 entity p50=0.438ms p95=0.660ms compute p50=0.372ms p95=0.593ms commit p50=0.066ms p95=0.092ms
game-v2 round=2 load=21.28 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23318716 cyc/tick=5582673 entity p50=0.429ms p95=0.640ms compute p50=0.368ms p95=0.569ms commit p50=0.061ms p95=0.089ms
game-base round=3 load=21.28 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=24587136 cyc/tick=5603098 entity p50=0.444ms p95=0.677ms compute p50=0.383ms p95=0.608ms commit p50=0.067ms p95=0.088ms
game-v2 round=3 load=21.28 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23078723 cyc/tick=5227445 entity p50=0.427ms p95=0.644ms compute p50=0.364ms p95=0.582ms commit p50=0.064ms p95=0.085ms
```

`tower-3x3` 官方配置另跑八轮（上面三轮里有被别的负载打断的）：

```text
game-base round=1 load=22.65 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=57929098 cyc/tick=17513197 entity p50=1.351ms p95=4.829ms compute p50=0.646ms p95=2.840ms commit p50=0.706ms p95=2.030ms
game-v2 round=1 load=22.04 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54963303 cyc/tick=23154038 entity p50=4.766ms p95=9.418ms compute p50=2.818ms p95=4.902ms commit p50=1.912ms p95=4.004ms
game-base round=2 load=26.12 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=57845743 cyc/tick=21957621 entity p50=3.758ms p95=6.520ms compute p50=2.122ms p95=4.167ms commit p50=1.052ms p95=2.396ms
game-v2 round=2 load=31.88 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55667237 cyc/tick=16737899 entity p50=1.345ms p95=1.450ms compute p50=0.662ms p95=0.717ms commit p50=0.682ms p95=0.774ms
game-base round=3 load=30.28 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=57983068 cyc/tick=16137584 entity p50=1.307ms p95=1.392ms compute p50=0.630ms p95=0.673ms commit p50=0.677ms p95=0.750ms
game-v2 round=3 load=30.28 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55470047 cyc/tick=16103412 entity p50=1.286ms p95=1.367ms compute p50=0.625ms p95=0.669ms commit p50=0.659ms p95=0.722ms
game-base round=4 load=30.28 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=57996133 cyc/tick=15808953 entity p50=1.273ms p95=1.343ms compute p50=0.617ms p95=0.656ms commit p50=0.659ms p95=0.708ms
game-v2 round=4 load=28.66 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55485989 cyc/tick=16018888 entity p50=1.283ms p95=1.349ms compute p50=0.623ms p95=0.658ms commit p50=0.661ms p95=0.712ms
game-base round=5 load=28.66 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=57993604 cyc/tick=19094171 entity p50=1.342ms p95=5.755ms compute p50=0.668ms p95=3.667ms commit p50=0.682ms p95=2.095ms
game-v2 round=5 load=28.85 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55036795 cyc/tick=23297914 entity p50=4.692ms p95=6.176ms compute p50=2.761ms p95=3.959ms commit p50=1.913ms p95=2.377ms
game-base round=6 load=33.58 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=58016936 cyc/tick=17462914 entity p50=1.437ms p95=1.572ms compute p50=0.718ms p95=0.821ms commit p50=0.706ms p95=0.793ms
game-v2 round=6 load=33.58 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55320253 cyc/tick=16143628 entity p50=1.312ms p95=1.448ms compute p50=0.637ms p95=0.685ms commit p50=0.680ms p95=0.771ms
game-base round=7 load=33.58 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=57988776 cyc/tick=16116403 entity p50=1.302ms p95=1.423ms compute p50=0.632ms p95=0.687ms commit p50=0.661ms p95=0.764ms
game-v2 round=7 load=31.45 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55526440 cyc/tick=16070975 entity p50=1.296ms p95=1.392ms compute p50=0.633ms p95=0.678ms commit p50=0.655ms p95=0.738ms
game-base round=8 load=31.45 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=57933821 cyc/tick=15636110 entity p50=1.276ms p95=1.381ms compute p50=0.611ms p95=0.651ms commit p50=0.663ms p95=0.752ms
game-v2 round=8 load=31.45 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55331706 cyc/tick=15513704 entity p50=1.253ms p95=1.346ms compute p50=0.603ms p95=0.647ms commit p50=0.649ms p95=0.719ms
```

`BENCH_SERVER_DEFAULTS=1` 三轮（这一组的 `chase-obstacles` 整段被别的负载打断，毫秒数是平时的五倍，
后面单独重跑了三轮）：

```text
game-base round=1 load=21.28 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=30872946 cyc/tick=8023384 entity p50=0.552ms p95=0.621ms compute p50=0.415ms p95=0.456ms commit p50=0.137ms p95=0.172ms
game-v2 round=1 load=21.28 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=28139445 cyc/tick=7510444 entity p50=0.518ms p95=0.586ms compute p50=0.388ms p95=0.429ms commit p50=0.130ms p95=0.161ms
game-base round=2 load=21.28 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=30859268 cyc/tick=7970380 entity p50=0.537ms p95=0.610ms compute p50=0.403ms p95=0.452ms commit p50=0.131ms p95=0.169ms
game-v2 round=2 load=21.28 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=28162107 cyc/tick=7595759 entity p50=0.523ms p95=0.595ms compute p50=0.389ms p95=0.433ms commit p50=0.132ms p95=0.165ms
game-base round=3 load=19.82 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=30871925 cyc/tick=8550003 entity p50=0.565ms p95=0.631ms compute p50=0.429ms p95=0.467ms commit p50=0.133ms p95=0.167ms
game-v2 round=3 load=19.82 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=28098026 cyc/tick=7377706 entity p50=0.522ms p95=0.589ms compute p50=0.386ms p95=0.429ms commit p50=0.134ms p95=0.165ms
game-base round=1 load=19.82 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=31185148 cyc/tick=8533778 entity p50=0.614ms p95=0.654ms compute p50=0.410ms p95=0.433ms commit p50=0.204ms p95=0.227ms
game-v2 round=1 load=19.82 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=29110030 cyc/tick=8804786 entity p50=0.624ms p95=0.661ms compute p50=0.421ms p95=0.449ms commit p50=0.202ms p95=0.224ms
game-base round=2 load=19.82 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=31201823 cyc/tick=9252440 entity p50=0.645ms p95=0.685ms compute p50=0.440ms p95=0.464ms commit p50=0.204ms p95=0.231ms
game-v2 round=2 load=19.82 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=29125951 cyc/tick=8528020 entity p50=0.611ms p95=0.645ms compute p50=0.411ms p95=0.433ms commit p50=0.199ms p95=0.220ms
game-base round=3 load=19.82 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=31182824 cyc/tick=9145077 entity p50=0.640ms p95=0.692ms compute p50=0.435ms p95=0.464ms commit p50=0.204ms p95=0.240ms
game-v2 round=3 load=18.47 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=29085160 cyc/tick=9044676 entity p50=0.648ms p95=0.970ms compute p50=0.436ms p95=0.733ms commit p50=0.189ms p95=0.263ms
game-base round=1 load=18.47 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=21326704 cyc/tick=9279328 entity p50=2.340ms p95=4.377ms compute p50=2.120ms p95=3.977ms commit p50=0.223ms p95=0.336ms
game-v2 round=1 load=18.47 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19935561 cyc/tick=8769481 entity p50=2.273ms p95=3.919ms compute p50=2.036ms p95=3.564ms commit p50=0.220ms p95=0.299ms
game-base round=2 load=18.47 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=21343304 cyc/tick=9685684 entity p50=2.436ms p95=4.110ms compute p50=2.176ms p95=3.771ms commit p50=0.239ms p95=0.338ms
game-v2 round=2 load=26.60 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19922115 cyc/tick=8516422 entity p50=2.247ms p95=3.647ms compute p50=2.035ms p95=3.381ms commit p50=0.200ms p95=0.277ms
game-base round=3 load=26.60 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=21312584 cyc/tick=9304927 entity p50=2.390ms p95=4.006ms compute p50=2.149ms p95=3.666ms commit p50=0.213ms p95=0.321ms
game-v2 round=3 load=26.60 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19929972 cyc/tick=8549072 entity p50=2.228ms p95=3.681ms compute p50=2.016ms p95=3.408ms commit p50=0.204ms p95=0.288ms
game-base round=1 load=31.18 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=21467410 cyc/tick=5461803 entity p50=0.446ms p95=0.704ms compute p50=0.378ms p95=0.638ms commit p50=0.065ms p95=0.095ms
game-v2 round=1 load=31.18 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19984788 cyc/tick=5001162 entity p50=0.433ms p95=0.657ms compute p50=0.365ms p95=0.595ms commit p50=0.064ms p95=0.091ms
game-base round=2 load=31.18 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=21370782 cyc/tick=5499747 entity p50=0.445ms p95=0.681ms compute p50=0.371ms p95=0.613ms commit p50=0.067ms p95=0.092ms
game-v2 round=2 load=31.18 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=20015232 cyc/tick=5221883 entity p50=0.431ms p95=0.646ms compute p50=0.361ms p95=0.590ms commit p50=0.065ms p95=0.092ms
game-base round=3 load=31.18 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=21340439 cyc/tick=5433413 entity p50=0.447ms p95=0.681ms compute p50=0.380ms p95=0.621ms commit p50=0.067ms p95=0.092ms
game-v2 round=3 load=31.18 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=20104301 cyc/tick=5340439 entity p50=0.438ms p95=0.663ms compute p50=0.369ms p95=0.609ms commit p50=0.062ms p95=0.090ms
```

### 34.4 mob_stress 和整服

`mob_stress` 三个场景 7 线程，整个测试进程的指令 / 周期（基点和最终版交替两次）：

```text
== base round=1 load=45.54 insn=161152512319 cyc=62369876520
== new round=1 load=56.40 insn=160987532337 cyc=49618154461
== base round=2 load=53.57 insn=160714019056 cyc=47616430105
== new round=2 load=53.57 insn=161316141459 cyc=48524302361
```

整服，每行一次运行，按运行先后排；`insn` / `cyc` 是整个服务端进程（含启动生成和搭场景）的合计，
实体两栏是场景搭好以后、去掉第一份 5 秒报告、按刻数加权的 ms / 刻：

| 场景 | 运行 | 负载（前→后） | 指令 | 周期 | 算阶段 | 落地阶段 |
|---|---|---|---|---|---|---|
| genload-heavy，45 秒 | base | 51.2→53.4 | 278.17G | 71.27G | 1.399 | 0.959 |
| genload-heavy，45 秒 | new | 62.9→72.1 | 277.81G | 76.68G | 1.578 | 1.335 |
| genload-heavy，45 秒 | new | 72.1→45.1 | 277.33G | 74.30G | 2.187 | 1.069 |
| genload-heavy，45 秒 | base | 45.1→22.6 | 282.77G | 71.72G | 0.876 | 0.532 |
| genload-heavy，150 秒 | new | 14.1→6.4 | 344.12G | 99.79G | 0.579 | 0.510 |
| genload-heavy，150 秒 | base | 6.4→15.5 | 346.13G | 104.78G | 0.978 | 0.709 |
| genload-heavy，150 秒 | base | 15.5→31.2 | 346.35G | 110.48G | 1.397 | 0.871 |
| genload-heavy，150 秒 | new | 31.2→19.5 | 347.63G | 116.90G | 1.799 | 0.926 |
| genload-heavy，150 秒 | base | 10.8→10.0 | 350.27G | 103.18G | 0.694 | 0.521 |
| genload-heavy，150 秒 | new | 10.0→7.1 | 344.69G | 99.78G | 0.687 | 0.519 |
| genload-heavy，150 秒 | new | 7.1→5.5 | 345.10G | 100.04G | 0.616 | 0.522 |
| genload-heavy，150 秒 | base | 5.5→5.6 | 356.62G | 103.83G | 0.693 | 0.485 |
| islands-4，45 秒 | base | 19.5→11.6 | 182.41G | 60.04G | 0.232 | 0.073 |
| islands-4，45 秒 | new | 11.6→14.0 | 181.83G | 63.72G | 0.720 | 0.115 |
| islands-4，45 秒 | new | 14.0→20.4 | 181.07G | 62.26G | 0.334 | 0.087 |
| islands-4，45 秒 | base | 20.4→14.1 | 182.34G | 62.47G | 0.384 | 0.087 |

### 34.5 验收

验收做了两遍：代码提交 `3d3bff530`（当时 `origin/main` 还是起点）和合进 `origin/main` `991b4e85a` 的合并
提交 `bcae00824`。两遍的对拍汇总相同（`mc-bamboo-vanilla` 和 `cache_diff` 都是对应提交的 release 二进制）：

```text
[entity-oracle java]          ENTITY ORACLE: 163 cases, 3513 steps, 0 mismatches
[move-oracle java]            MOVE ORACLE: 116 cases, 0 mismatches
[machine java]                MACHINE RESULT: 0 mismatches
[natural-spawn java]          natural-spawn: 3173 cases, 0 mismatches
[mob-oracle java --show 2000] mob oracle: 237 mismatches（和改前相同）
cache_diff 4000               合计：0 刻不一致（应为 0）
cache_diff 4000 immediate     合计：0 刻不一致（应为 0）
```

并行驱动自己的逐位对照：`entity_driver_scenes` 行里的 `digest`（全部实体的位置、速度、朝向、是否着地
逐位折成一个数），基点和最终版、7 条和 2 条线程、两种配置各跑一遍：

```text
game-base scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4
game-v2 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4
game-base scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8
game-v2 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8
game-base scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8
game-v2 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8
game-base scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4
game-v2 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4
game-base scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8
game-v2 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8
game-base scene=chase-obstacles threads=2 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8
game-v2 scene=chase-obstacles threads=2 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8
game-base scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162
game-v2 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162
game-base scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd
game-v2 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd
game-base scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1
game-v2 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1
game-base scene=pasture-500 threads=2 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162
game-v2 scene=pasture-500 threads=2 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162
game-base scene=tower-3x3 threads=2 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd
game-v2 scene=tower-3x3 threads=2 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd
game-base scene=chase-obstacles threads=2 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1
game-v2 scene=chase-obstacles threads=2 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1
```

测试（debug）：`cargo test -p mc-bamboo-world -p mc-bamboo-blocks -p mc-bamboo-game -p mc-bamboo-loadtest`

```text
# 合并前（3d3bff530）
mc-bamboo-world     228 passed; 0 failed; 5 ignored
mc-bamboo-blocks   1648 passed; 0 failed; 10 ignored
mc-bamboo-game     2324 passed; 0 failed; 38 ignored（另 5 个集成测试文件 17 项全过）
mc-bamboo-loadtest   48 passed; 0 failed; 0 ignored
# 合并后（bcae00824）
mc-bamboo-world     228 passed; 0 failed; 5 ignored
mc-bamboo-blocks   1648 passed; 0 failed; 10 ignored
mc-bamboo-game     第 1 遍 2335 passed; 1 failed; 38 ignored；第 2–4 遍 2336 passed; 0 failed; 38 ignored
                   （另 5 个集成测试文件 17 项全过）
mc-bamboo-loadtest   48 passed; 0 failed; 0 ignored
```

失败的那一项是 main 新加的 `world::datapack_tests::two_worlds_in_one_process_read_their_own_tags`，
`crates/mc-bamboo-game/src/region/column.rs:364` 的调试断言「版本号说是原样，逐项比较却不认为原样：有写
路径没换版本号」。把这一项单独并发 12 份、各跑 5 轮（调试版测试二进制直接跑，`--test-threads 1`）：

```text
合并后的分支（bcae00824）   5 failed of 60    2 failed of 60
不含这次改动的 main（991b4e85a）   4 failed of 60    7 failed of 60
```

协议探针：

```text
# 合并前（3d3bff530）
tools/probe.sh . 35850
  PROBE RESULT 951/951 checks passed
  shutdown: fresh server exited normally
  WORLD-DIR RESULT: official codecs read every item; broken-file self-check passed
PROBE_ISLANDS=default PROBE_ISLAND_THREADS=default tools/probe.sh . 35860
  PROBE RESULT 951/951 checks passed
  shutdown: fresh server exited normally
  WORLD-DIR RESULT: official codecs read every item; broken-file self-check passed
# 合并后（bcae00824；main 加了检查项）
tools/probe.sh . 35850
  PROBE RESULT 973/973 checks passed
  shutdown: fresh server exited normally
  WORLD-DIR RESULT: official codecs read every item; broken-file self-check passed
PROBE_ISLANDS=default PROBE_ISLAND_THREADS=default tools/probe.sh . 35860
  PROBE RESULT 973/973 checks passed
  shutdown: fresh server exited normally
  WORLD-DIR RESULT: official codecs read every item; broken-file self-check passed
```

---

## 35. `entity_ids()` 逐个克隆与整表 `iter_public()` 扫描改造的原始测量

对应 `performance-optimizations.md` 第 58 节（提交 `79e67ebee` .. `e43f536a5`，2026-12-05）。

### 35.1 平常刻临时插桩频次与耗时

在基线 `d982d24d2` 上临时记录各候选调用点的调用次数与墙钟耗时（`tick-bench` 500 刻、`mob_stress` 7 线程 3 轮 × (20 预热 + 50 测量) = 210 刻；未列出的点在对应场景中均为 0 次）：

```text
SCAN-PROBE label=islands-8 ticks=500
  game.wither_boss.tick               calls=500      calls/tick=1.000 us/tick=4.32 total_ms=2.162
  game.ender_pearl.live_pearls        calls=500      calls/tick=1.000 us/tick=3.73 total_ms=1.867
SCAN-PROBE label=spread-16 ticks=500
  game.wither_boss.tick               calls=500      calls/tick=1.000 us/tick=0.02 total_ms=0.009
  game.ender_pearl.live_pearls        calls=500      calls/tick=1.000 us/tick=0.02 total_ms=0.010
SCAN-PROBE label=mixed-natural ticks=210
  natural.SpawnState.create           calls=210      calls/tick=1.000 us/tick=6.72 total_ms=1.411
SCAN-PROBE label=structure-spawn ticks=210
  natural.SpawnState.create           calls=210      calls/tick=1.000 us/tick=1.53 total_ms=0.321
SCAN-PROBE label=monument-spawn ticks=210
  natural.SpawnState.create           calls=210      calls/tick=1.000 us/tick=2.17 total_ms=0.456
```

### 35.2 固定工作量 A/B/A/B 原文（2000 实体）

`base` 来自 `git archive 79e67ebee`，`new` 为 `cb364db73`（`e43f536a5` 上另复核 `explosion_blast`：2000 实体 p50 642,416 ns / 1887.9 allocs，8000 实体 p50 640,875 ns / 1889.6 allocs）。

```text
explosion_blast base round=1 load=19.44 insn/op=194738528 p50=15939459 mean=15641740 allocs/op=85284.9
explosion_blast new round=1 load=19.44 insn/op=13155845 p50=641792 mean=678608 allocs/op=1901.2
explosion_blast base round=2 load=19.44 insn/op=201763283 p50=15288542 mean=15563573 allocs/op=85284.9
explosion_blast new round=2 load=19.44 insn/op=13147264 p50=638917 mean=646169 allocs/op=1901.2
explosion_blast new-long(500) round=1 load=19.44 insn/op=14432979 p50=631959 mean=633459 allocs/op=1886.8
firework_explode base round=1 load=19.44 insn/op=37947007 p50=3326916 mean=3327981 allocs/op=16730.2
firework_explode new round=1 load=19.44 insn/op=112782 p50=833 mean=12060 allocs/op=44.4
firework_explode base round=2 load=19.44 insn/op=36478794 p50=2912000 mean=2958179 allocs/op=16730.2
firework_explode new round=2 load=19.44 insn/op=86539 p50=833 mean=8665 allocs/op=44.4
firework_explode new-long(500) round=1 load=19.44 insn/op=23200 p50=792 mean=1111 allocs/op=5.6
piglin_anger base round=1 load=19.44 insn/op=877084 p50=51917 mean=63683 allocs/op=257.1
piglin_anger new round=1 load=19.44 insn/op=228631 p50=15334 mean=22102 allocs/op=173.4
piglin_anger base round=2 load=19.44 insn/op=951693 p50=52209 mean=63269 allocs/op=257.1
piglin_anger new round=2 load=19.44 insn/op=280531 p50=16125 mean=19025 allocs/op=173.4
piglin_anger new-long(500) round=1 load=19.44 insn/op=260241 p50=15084 mean=15376 allocs/op=173.0
dragon_flame_discard base round=1 load=19.44 insn/op=36237834 p50=3153000 mean=3065756 allocs/op=16685.0
dragon_flame_discard new round=1 load=19.44 insn/op=52599 p50=458 mean=2090 allocs/op=1.1
dragon_flame_discard base round=2 load=19.44 insn/op=36367201 p50=3064458 mean=3020075 allocs/op=16685.0
dragon_flame_discard new round=2 load=19.44 insn/op=11674 p50=375 mean=1208 allocs/op=1.1
dragon_flame_discard new-long(500) round=1 load=19.44 insn/op=22103 p50=292 mean=319 allocs/op=1.0
natural_spawn_state base round=1 load=19.44 insn/op=1312560 p50=90083 mean=105352 allocs/op=219.0
natural_spawn_state new round=1 load=19.44 insn/op=920049 p50=53667 mean=63192 allocs/op=218.0
natural_spawn_state base round=2 load=19.44 insn/op=1277989 p50=77667 mean=88258 allocs/op=219.0
natural_spawn_state new round=2 load=18.20 insn/op=912917 p50=50375 mean=56246 allocs/op=218.0
natural_spawn_state new-long(500) round=1 load=18.20 insn/op=879564 p50=58125 mean=63135 allocs/op=218.0
place_armor_stand base round=1 load=18.20 insn/op=603404 p50=19417 mean=33210 allocs/op=18.2
place_armor_stand new round=1 load=18.20 insn/op=319413 p50=4042 mean=17065 allocs/op=18.1
place_armor_stand base round=2 load=18.20 insn/op=543910 p50=19500 mean=26035 allocs/op=18.3
place_armor_stand new round=2 load=18.20 insn/op=278363 p50=4000 mean=7085 allocs/op=18.2
place_armor_stand new-long(500) round=1 load=18.20 insn/op=242965 p50=3791 mean=4368 allocs/op=18.1
place_cushion base round=1 load=18.20 insn/op=325670 p50=5417 mean=20727 allocs/op=48.1
place_cushion new round=1 load=18.20 insn/op=279987 p50=2542 mean=17825 allocs/op=48.1
place_cushion base round=2 load=18.20 insn/op=295805 p50=5417 mean=14088 allocs/op=48.1
place_cushion new round=2 load=18.20 insn/op=233220 p50=1916 mean=8802 allocs/op=48.2
place_cushion new-long(500) round=1 load=18.20 insn/op=197994 p50=1875 mean=2251 allocs/op=9.7
place_end_crystal base round=1 load=18.20 insn/op=491139 p50=19625 mean=25948 allocs/op=2.2
place_end_crystal new round=1 load=18.20 insn/op=158338 p50=459 mean=2348 allocs/op=2.2
place_end_crystal base round=2 load=18.20 insn/op=242668 p50=19209 mean=22577 allocs/op=2.1
place_end_crystal new round=2 load=18.20 insn/op=-104224 p50=417 mean=1552 allocs/op=2.1
place_end_crystal new-long(500) round=1 load=18.20 insn/op=149498 p50=417 mean=591 allocs/op=2.1
attack_sweep base round=1 load=18.20 insn/op=551201 p50=22625 mean=29344 allocs/op=18.2
attack_sweep new round=1 load=18.20 insn/op=86408 p50=1791 mean=7911 allocs/op=18.2
attack_sweep base round=2 load=18.20 insn/op=530184 p50=23792 mean=26285 allocs/op=18.2
attack_sweep new round=2 load=18.20 insn/op=71254 p50=1875 mean=3682 allocs/op=18.2
attack_sweep new-long(2000) round=1 load=18.20 insn/op=41871 p50=1792 mean=1998 allocs/op=17.1
attack_mace base round=1 load=18.20 insn/op=587539 p50=23958 mean=36048 allocs/op=45.8
attack_mace new round=1 load=18.20 insn/op=115115 p50=2000 mean=12858 allocs/op=45.8
attack_mace base round=2 load=18.20 insn/op=555820 p50=23000 mean=27783 allocs/op=45.8
attack_mace new round=2 load=18.20 insn/op=90448 p50=2000 mean=6414 allocs/op=45.8
attack_mace new-long(2000) round=1 load=18.20 insn/op=47504 p50=1958 mean=2418 allocs/op=21.7
dragon_crystals base round=1 load=18.20 insn/op=1106828 p50=62958 mean=64240 allocs/op=0.0
dragon_crystals new round=1 load=18.20 insn/op=12899 p50=1250 mean=1415 allocs/op=0.0
dragon_crystals base round=2 load=18.20 insn/op=1105721 p50=63791 mean=65024 allocs/op=0.0
dragon_crystals new round=2 load=18.20 insn/op=9154 p50=1291 mean=1325 allocs/op=0.0
dragon_crystals new-long(2000) round=1 load=18.20 insn/op=29060 p50=1292 mean=1305 allocs/op=0.0
command_looking_at base round=1 load=18.20 insn/op=405748 p50=21542 mean=23373 allocs/op=0.0
command_looking_at new round=1 load=18.20 insn/op=46906 p50=959 mean=1903 allocs/op=0.1
command_looking_at base round=2 load=18.20 insn/op=420982 p50=21166 mean=22858 allocs/op=0.0
command_looking_at new round=2 load=18.20 insn/op=46349 p50=1000 mean=1894 allocs/op=0.1
command_looking_at new-long(2000) round=1 load=18.20 insn/op=24768 p50=1000 mean=1123 allocs/op=0.0
command_select_box base round=1 load=18.20 insn/op=2178688 p50=127375 mean=132392 allocs/op=2003.0
command_select_box new round=1 load=18.20 insn/op=4036 p50=125 mean=415 allocs/op=2.0
command_select_box base round=2 load=18.20 insn/op=2176821 p50=125959 mean=130759 allocs/op=2003.0
command_select_box new round=2 load=18.20 insn/op=4986 p50=125 mean=186 allocs/op=2.0
command_select_box new-long(2000) round=1 load=18.20 insn/op=3382 p50=125 mean=115 allocs/op=2.0
command_select_type base round=1 load=18.20 insn/op=2357213 p50=135250 mean=139444 allocs/op=2004.0
command_select_type new round=1 load=18.59 insn/op=7962 p50=167 mean=427 allocs/op=4.0
command_select_type base round=2 load=18.59 insn/op=2355846 p50=130916 mean=135199 allocs/op=2004.0
command_select_type new round=2 load=18.59 insn/op=5268 p50=208 mean=276 allocs/op=4.0
command_select_type new-long(2000) round=1 load=18.59 insn/op=6308 p50=167 mean=211 allocs/op=4.0
```

### 35.3 超快项多轮精确指令数（load=7.55）

```text
wither_boss_tick ent=2000 base(2000) insn/op: r1=102191.6 r2=101993.0
wither_boss_tick ent=2000 new(200000) insn/op: r1=700.4 r2=705.3
ender_pearl_live ent=2000 base(2000) insn/op: r1=97645.3 r2=98042.1
ender_pearl_live ent=2000 new(200000) insn/op: r1=560.6 r2=563.2
map_tick ent=2000 base(2000) insn/op: r1=98866.6 r2=98774.0
map_tick ent=2000 new(50000) insn/op: r1=3187.6 r2=3167.7
wither_boss_tick ent=8000 base(1000) insn/op: r1=407508.2 r2=410962.8
wither_boss_tick ent=8000 new(200000) insn/op: r1=652.8 r2=669.4
ender_pearl_live ent=8000 base(1000) insn/op: r1=390222.0 r2=384267.2
ender_pearl_live ent=8000 new(200000) insn/op: r1=566.6 r2=567.4
firework_explode ent=8000 base(10) insn/op: r1=145924339.0 r2=146626988.1
firework_explode ent=8000 new(5000) insn/op: r1=23155.4 r2=22395.8
```

### 35.4 平常的刻（`tick-bench`，1500 刻，A/B/A/B）

```text
islands-8 base round=1 load=17.58 mean=4.6343 p50=2.9678 p95=12.5026 p99=26.9017 max=29.1433 | cpu 4.6338 | instructions=91519649 cycles=18579825 | total=11041353 per_tick=7360.9
islands-8 new round=1 load=15.19 mean=4.6123 p50=2.9212 p95=12.6132 p99=26.9847 max=28.3655 | cpu 4.6118 | instructions=91393740 cycles=18505591 | total=11035488 per_tick=7357.0
islands-8 base round=2 load=13.25 mean=4.5819 p50=2.9060 p95=12.4448 p99=26.8697 max=28.6747 | cpu 4.5816 | instructions=91509873 cycles=18426613 | total=11031451 per_tick=7354.3
islands-8 new round=2 load=12.35 mean=4.6000 p50=2.9012 p95=12.5454 p99=26.8602 max=28.4836 | cpu 4.5997 | instructions=91396944 cycles=18504432 | total=11035949 per_tick=7357.3
spread-16 base round=1 load=10.68 mean=0.5583 p50=0.2510 p95=2.9023 p99=3.2007 max=3.4635 | cpu 0.5582 | instructions=12755503 cycles=2219483 | total=594896 per_tick=396.6
spread-16 new round=1 load=10.68 mean=0.5432 p50=0.2385 p95=2.8617 p99=3.0648 max=3.3256 | cpu 0.5431 | instructions=12790782 cycles=2184300 | total=598763 per_tick=399.2
spread-16 base round=2 load=10.68 mean=0.5449 p50=0.2405 p95=2.8598 p99=3.0746 max=3.2751 | cpu 0.5448 | instructions=12762718 cycles=2190681 | total=598148 per_tick=398.8
spread-16 new round=2 load=9.90 mean=0.5472 p50=0.2377 p95=2.8959 p99=3.0929 max=3.3158 | cpu 0.5471 | instructions=12790541 cycles=2205473 | total=597676 per_tick=398.5
```

### 35.5 一致性验收原文（提交 `e43f536a5`）

```text
ENTITY ORACLE: 163 cases, 3513 steps, 0 mismatches
MOVE ORACLE: 116 cases, 0 mismatches
machine: 18 runs (1070 ticks), 6 beacon runs (1150 ticks), 6 conduit runs (455 ticks), 2 brush runs (260 ticks)
MACHINE RESULT: 0 mismatches
cache_diff 4000            合计：0 刻不一致（应为 0）
cache_diff 4000 immediate  合计：0 刻不一致（应为 0）
natural-spawn: 3173 cases, 0 mismatches
trade-oracle: 1916 cases (45 repriced by reputation), 0 mismatches
mob oracle: 237 mismatches            # --show 2000，和改前相同
PROBE RESULT 951/951 checks passed    # port 35900，正常关服，WORLD-DIR 通过
PROBE RESULT 951/951 checks passed    # PROBE_ISLANDS=default PROBE_ISLAND_THREADS=default，port 35910
```

## 36. 单人跑图 `Can't keep up` 的测量（2026-12-06，分支 `explore-lag`）

改法和结论见 `performance-optimizations.md` 第 59 节。这里记复现方法、读数口径和原文数字。

### 36.1 复现方法

真 `bamboo` 发行二进制（`cargo build --release -p mc-bamboo --bin bamboo`），每次新建服务端目录：

```text
# server.properties
online-mode=false
server-port=<端口>
server-ip=127.0.0.1
view-distance=8
gamemode=creative
level-seed=<种子>
spawn-protection=0
allow-flight=true

# bamboo.toml（玩家的配置，其余缺省）
entity_threads = 8
redstone_cache = true
```

1. 环境变量 `BAMBOO_PROFILE=5 BAMBOO_PROFILE_SLOW_MS=0` 起服，标准输入接一个命名管道当控制台；
2. 站桩假玩家暖场 15 秒（`--bots 1 --pattern stand --name-prefix Warm --duration 15`）：冷启动的新世界里
   出生落地会超时，回退到 y=-63 的石头里，飞行假玩家从那里出发会一直被拉回；
3. 飞行假玩家：`mc-bamboo-loadtest --bots 1 --pattern fly --layout spread --speed 33 --duration <秒> --json …`
   （也跑了 `--speed 21.6`）；
4. 飞行期间每 5 秒往控制台写 `execute as Bot0000 at @s positioned over motion_blocking run tp ~ ~25 ~`，把它
   抬到脚下地表上方 25 格（真人跑图大致贴着地形飞；假玩家不认地形，固定高度会撞山）。压测工具这轮改了两处
   才飞得起来：被拉回同一点时按「原高 / 爬升 8 格的倍数 / 原高」轮换（`motion.rs`），`player_position`
   照相对位解析（`wire.rs`，原来把 `~ ~25 ~` 当成绝对坐标 (0, 25, 0)），提交 `72a216b9e`；
5. 抢 CPU 的负载：飞行开始前起 N 个死循环（`perl -e '1 while 1'`，普通优先级；或者先把自己设成
   `QOS_CLASS_USER_INITIATED` 的 Python 死循环，经 `taskpolicy -a` 起），飞完杀掉；
6. 窗口取飞行开始后第 10 秒到假玩家离开前 1 秒；从慢刻明细逐刻算分位数（不是报告直方图的桶下界）。

列的口径（慢刻明细里每刻一行）：`整刻` = `total`；`迟到` = `late`；`等 Director 交回` = 这一刻记下的
`director_recall_wait_us` 之和（`recall`）；`交接缝` = `wait − Σ岛 busy`；`实体算阶段` = 岛阶段
`entity_compute`；「迟到 + 整刻 > 100 ms」正好是混合驱动报 `Can't keep up` 的条件。

**macOS 的 QoS 上限**：这台机器上由后台进程（不是终端或图形界面）拉起的进程，线程设 `QOS_CLASS_USER_INTERACTIVE` /
`USER_INITIATED` 返回 0 但不生效，`ps -M` 的 PRI 还是 27–31；`taskpolicy -a <程序>`（按应用的资源策略）
起的进程才是 46 / 37。实测：

```text
不加 -a：USER_INTERACTIVE 29T  USER_INITIATED 29T  DEFAULT 28T  UTILITY 20T  BACKGROUND 4T
加 -a：  USER_INTERACTIVE 46T  USER_INITIATED 37T  DEFAULT 31T  UTILITY 20T
改后服务端（加 -a，飞行中）：23 条线程 46T（主控、Director、岛线程、实体池），27 条 31T（计算池、IO、网络等）
```

`performance-optimizations.md` 第 6 节的旧记录「把线程设成高优先级对睡过头的幅度没有可测的影响」很可能也是在这个上限下量的。

### 36.2 不抢 CPU（改前二进制）

```text
seed 12345 v33 300s: reports ticks=5835 mean=2.48 p99(median of reports)=5.77 max=22.36 over50=0; can't keep up 0
seed 12345 v21.6 150s: ticks=2783 tick_total p50=1.49 p99=5.89 p99.9=12.14 max=15.53 >50ms=0; late+total p50=6.58 p99=13.15 max=30.41 >100ms=0
seed 20261116 v33 150s: ticks=2781 tick_total p50=1.87 p99=10.88 p99.9=15.25 max=21.15 >50ms=0; late+total p50=6.27 p99=14.88 max=29.73 >100ms=0
seed 1 v33 150s:        ticks=2793 tick_total p50=1.97 p99=9.42 p99.9=20.00 max=41.67 >50ms=0; late+total p50=6.47 p99=14.34 max=44.40 >100ms=0
seed 42 v33 150s:       ticks=2783 tick_total p50=1.97 p99=17.95 p99.9=29.89 max=41.43 >50ms=0; late+total p50=6.44 p99=26.80 max=49.35 >100ms=0
```

关服那一刻 195–216 ms（假玩家离开之后，不在窗口里）。慢刻（迟到 + 整刻 ≥ 15 ms）各段平均每刻：

| 种子 | 慢刻数 | 岛在跑 | 其中实体算阶段 | 随机刻 | 开始迟到 | 其中等 Director 交回 | 交接缝 |
|---|---:|---:|---:|---:|---:|---:|---:|
| 1 | 23 | 9.18 | 4.61 | 1.59 | 8.41 | 4.01 | 4.01 |
| 42 | 98 | 9.20 | 4.92 | 1.62 | 8.03 | 5.09 | 5.62 |
| 20261116 | 27 | 7.55 | 4.08 | 1.82 | 6.00 | 2.79 | 3.58 |
| 12345（21.6） | 10 | 5.30 | 1.76 | 1.61 | 8.36 | 3.51 | 4.40 |

两段最重的单刻：种子 1 第 1952 刻 `total=41.67 late=2.73 wait=38.88 recall=3.74`，岛 `busy=8.74`
（交接缝 30 ms，`island_handoff` 最大 26.475 ms）；种子 42 第 1693 刻 `total=41.43 late=7.92 wait=40.89
recall=17.05`，岛 `busy=23.56`（其中 `encode_body` 8.34、`storage_encode` 3.90）。

### 36.3 限到 4 个能效核（改前二进制，`taskpolicy -c background`）

```text
seed 12345 v33 150s: ticks=1996 tick_total p50=12.84 p99=64.88 p99.9=100.28 max=128.80 >50ms=68 >100ms=3
late+total p50=57.74 p99=127.90 max=286.76 >100ms(=behind>50)=649
reports: ticks=2034 mean=17.98 over50=80; master_busy mean=1.380 max=16.776; island_busy mean=11.717 max=91.409
can't keep up: 653
迟到 + 整刻 ≥ 100 ms 的 649 刻平均每刻：late 103.01、recall 9.96、交接缝 5.73、岛在跑 0.69、Director 事件 2.08 ms
```

`background` 是整个进程的上限，线程再设 QoS 也被压住，所以这一组只用来复现，不拿来比改前改后。

### 36.4 改前 / 改后交替（种子 12345、33 格/秒、120 s，abstat 口径）

列：刻数、整刻 p50 / p99 / 最大、超 50 ms、迟到 + 整刻 p99 / 最大、超 100 ms、`Can't keep up` 条数、
迟到 p50 / p99、等 Director 交回 p99 / 最大、交接缝 p99、每刻交付区块（报告均值）。

```text
# 第 1 组：taskpolicy -a 起服，14 个普通优先级死循环
run                            ticks     p50     p99     max     o50    bp99    bmax    o100    keep  late50  late99   rec99  recmax   gap99   deliv
ahog-base-r1                    2187    4.52   40.83   83.97       6   61.84   92.21       0       0    7.60   28.51   20.88   45.24   21.54    2.16
ahog-base-r2                    2187    4.42   35.63   55.04       2   54.51   76.33       0       0    5.00   26.51   20.12   37.59   18.80    2.16
ahog-base-r3                    2198    3.74   27.75   51.03       1   40.70   69.17       0       0    3.37   14.09   11.41   34.80   12.37    2.17
ahog-fix-r1                     2191    1.59    4.26    6.22       0    6.29    8.23       0       0    2.02    2.04    0.03    0.09    0.04    2.16
ahog-fix-r2                     2200    1.59    4.29    8.97       0    5.31    9.99       0       0    1.02    1.03    0.03    0.11    0.04    2.17
ahog-fix-r3                     2195    1.62    4.61    6.94       0    5.63    7.96       0       0    1.02    1.04    0.03    0.40    0.04    2.16
实体算阶段 p99 / 最大：改前 17.03/37.85、13.47/30.87、11.63/30.12；改后 1.76/2.50、1.78/3.14、2.02/3.50 ms
客户端收区块 / 秒：改前 41.1、41.6、41.5；改后 40.9、41.1、41.8

# 第 2 组：taskpolicy -a 起服，14 个 QoS user-initiated 死循环（也经 taskpolicy -a）
qhog-base-r1                     436  111.74  662.75  947.20     335  969.67 1605.22     332     335   50.25  689.42  874.46 1433.73  495.89    1.18
qhog-base-r2                     484   81.43  701.25 1070.34     345  790.76 1083.81     370     371   58.91  564.29  755.39 1023.72  627.25    0.00
qhog-base-r3                     404  117.84  758.01 1085.57     306  962.61 1278.39     335     335   64.00  612.54  925.08 1112.19  625.40    1.05
qhog-fix-r1                     2217    0.16    1.27    2.60       0    3.25    4.10       0       0    2.02    2.07    0.03    0.81    0.07    0.12
qhog-fix-r2                     2194    0.16    1.20  234.49       1    3.22  236.51       1       1    2.02    2.06    0.03    5.99    0.07    0.13
qhog-fix-r3                     2205    0.14    1.46   10.24       0    3.46   12.26       0       0    2.02    2.07    0.03    0.13    0.04    0.08
qhog-fix-r2 那 1 条：slow tick 1753: total=234.49 late=2.02 wait=0.00 recall=0.01 | inbox=234.43（控制台的 positioned over 碰到未生成区块）
inbox 超 20 ms 的刻：改前 71 / 15 / 20，改后 0 / 1 / 0；客户端收区块 / 秒：改前 5.9 / 2.7 / 5.0，改后 3.6 / 3.8 / 3.2

# 第 3 组：不加 -a（QoS 不生效，只有收回和实体池两项），14 个普通优先级死循环
hog-base-r1                     2193    3.94   29.38   43.88       0   42.47   67.91       0       0    3.33   16.61   14.28   31.39   16.52    2.16
hog-base-r2                     2208    3.67   13.40   39.05       0   21.07   52.11       0       0    4.77   10.06    4.41   23.70    4.87    2.16
hog-base-r3                     2187    4.13   30.95   47.62       0   48.60   69.15       0       0    8.91   20.93   14.34   25.50   15.36    2.17
hog-fix-r1                      2199    3.62   13.34   31.68       0   21.51   50.61       0       0    3.68    9.76    8.11   24.35    8.69    2.16
hog-fix-r2                      2192    4.16   21.82   31.49       0   39.23   60.36       0       0    8.55   22.40   14.86   30.73   16.40    2.16
hog-fix-r3                      2191    3.73   16.19   36.80       0   28.47   53.86       0       0    9.00   16.53   10.13   33.80   10.16    2.16
实体算阶段 p99 / 最大 / 超 10 ms：改前 11.96/27.42/42、6.05/11.38/4、11.22/22.41/34；改后 4.06/9.46/0、4.87/9.79/0、5.45/8.91/0
客户端收区块 / 秒：改前 41.0、41.4、40.8；改后 41.7、41.3、41.0

# 第 4 组：taskpolicy -a 起服，不另加死循环（脚本里 HOGS=0 时 `jot - 1 0` 倒着数出 2 个，每轮实际多 2 个
# 普通优先级死循环，改前改后一样；同机其它子代理在编译，1 分钟负载 8–33）。quiet-base-r1 假玩家卡在
# (89.8, 121, -23.5) 附近、每秒只收 2.7 个区块，作废；中位数用改前 r2–r4
quiet-base-r1                   2191    1.08    7.91   38.93       0   15.38   42.21       0       0    5.02    6.75    2.27   18.49    1.82    0.00
quiet-base-r2                   2195    2.70   22.24   47.98       0   38.54   62.06       0       0    9.44   17.50   10.85   25.23   13.20    2.15
quiet-base-r3                   2200    3.74   33.69   50.60       1   53.07   69.01       0       0    8.56   22.27   15.62   42.56   17.99    2.15
quiet-base-r4                   2193    1.68    8.66   24.25       0   19.35   43.69       0       0    8.63   10.12    2.66   27.58    3.45    2.17
quiet-fix-r1                    2181    1.71    4.08    6.91       0    5.72    7.94       0       0    1.03    2.04    0.03    0.09    0.05    2.16
quiet-fix-r2                    2188    1.47    4.01   11.85       0    5.91   13.89       0       0    2.02    2.05    0.03    0.07    0.04    2.16
quiet-fix-r3                    2185    1.54    3.78    4.95       0    5.66    6.81       0       0    2.02    2.04    0.03    0.04    0.04    2.17
实体算阶段 p99 / 最大 / 超 10 ms：改前 10.35/33.88/27、12.78/46.34/41、2.31/10.84/1；改后 1.85/3.56/0、1.57/10.05/1、1.39/1.96/0
客户端收区块 / 秒：改前 40.88、40.88、41.26；改后 41.03、40.72、41.12

# Director 每小批计时（临时补丁，没提交）：async_pump 一小批（最多 8 个回执）超过 3 ms 打一行
dirlog-s42（种子 42、33 格/秒、120 s、同机 1 分钟负载 112）：慢刻明细 2699 刻，dirpump 0 行

# 第 5 组：第 1 组的条件（taskpolicy -a 起服、14 个普通优先级死循环），改前 / 只提优先级 / 三项全上三方交替。
# fix、prio 两个二进制都是 c883af0c7 现编；prio = 1582ad3c4 的 parallel.rs（worker_loop 开头加 raise_tick_thread）
# + 反向应用 55568a508。prio 飞行中 ps -M：23 条 46T、20 条 31T、2 条 30T、4 条 29T、1 条 28T
attr-base-r1                    2190    4.33   39.46   55.70       5   60.75   78.63       0       0    7.06   24.89   20.17   39.22   21.78    2.17
attr-base-r2                    2186    4.87   48.04   79.47      17   66.57   91.08       0       0    8.00   27.72   22.02   36.38   25.06    2.16
attr-base-r3                    2187    4.06   34.69   49.76       0   52.14   74.51       0       0    6.79   20.57   15.54   42.50   16.60    2.16
attr-fix-r1                     2189    1.44    4.53    7.10       0    6.55    9.11       0       0    2.02    2.03    0.04    0.08    0.05    2.16
attr-fix-r2                     2185    1.53    4.26    6.06       0    6.27    8.08       0       0    2.02    2.04    0.03    0.08    0.04    2.15
attr-fix-r3                     2197    1.63    4.05    8.90       0    6.06   10.92       0       0    2.02    2.04    0.03    0.10    0.04    2.16
attr-prio-r1                    2184    1.46    4.03    8.98       0    6.04   11.00       0       0    2.02    2.03    0.03    1.20    0.04    2.16
attr-prio-r2                    2190    1.50    4.20    8.84       0    6.22   10.86       0       0    2.02    2.05    0.04    0.10    0.04    2.17
attr-prio-r3                    2182    1.53    3.92    9.39       0    5.94   11.42       0       0    2.02    2.04    0.04    2.11    0.04    2.16
median by name:
  base (n=3)                  2187.0    4.33   39.46   55.70     5.0   60.75   78.63     0.0     0.0    7.06   24.89   20.17   39.22   21.78    2.16
  fix (n=3)                   2189.0    1.53    4.26    7.10     0.0    6.27    9.11     0.0     0.0    2.02    2.04    0.03    0.08    0.04    2.16
  prio (n=3)                  2184.0    1.50    4.03    8.98     0.0    6.04   11.00     0.0     0.0    2.02    2.04    0.04    1.20    0.04    2.16
实体算阶段 p99 / 最大 / 超 10 ms：改前 13.89/33.08/115、17.93/39.63/146、13.58/25.00/88；只提优先级 2.07/3.04/0、
1.86/7.26/0、1.86/2.68/0；三项全上 2.37/4.05/0、2.26/4.10/0、2.00/4.86/0
客户端收区块 / 秒：改前 41.69、41.35、41.69；只提优先级 41.41、41.76、41.35；三项全上 40.88、39.93、41.16
```

## 37. 实体读方块路径再提速的测量（2026-12-07，分支 `perf-read-path`）

`performance-optimizations.md` 第 60 节的原始数字。机器 14 核（10P + 4E），同机另有别的代理在编译，
每行带当时的 1 分钟负载。

### 37.1 命令

```bash
# 三个场景：mc-bamboo-game 的 release 测试二进制，每个版本拷一份后交替跑（命令同第 34.1 节）
cargo test --release -p mc-bamboo-game --lib --no-run
BENCH_SCENE=<pasture|tower|chase> BENCH_WARMUP=<200|50> BENCH_TICKS=<1000|400> BENCH_ENTITY_THREADS=<1|7|2|0> \
  [BENCH_SERVER_DEFAULTS=1] <mc_bamboo_game 测试二进制> entity_driver_scenes --ignored --nocapture --test-threads 1
# 交替：每轮三个场景，每个场景里各版本依次跑一次，下一轮换先后（第 r 轮从第 r-1 个版本开始）

# 整服（同第 34.1 节）：打出 bench scenario ready 后连假玩家，结束后按记下的 PID 给服务端发 SIGINT
BAMBOO_PROFILE=5 /usr/bin/time -l bamboo-loadtest serve --addr 127.0.0.1:<端口> --scenario genload-heavy \
  --max-players 500 --view-distance 8 --server-defaults
bamboo-loadtest --addr 127.0.0.1:<端口> --duration 45 --ramp 1 --bots 1 --pattern stand --layout cluster
```

三个版本：`game-base` = 起点 `700eebe63`；`game-a` = 只加两区块缓存（`0e6e90d0c` 的代码，基准文件是起点的）；
`game-final` = `09f761b8a`。整服只比 `loadtest-base`（起点）和 `loadtest-final`（`09f761b8a`）。

命中率插桩（临时，不提交）：在 `ChunkStoreRef::block` 里用线程本地状态模拟几种假想缓存（只记一个、两格 LRU、
两格不换位、按区块坐标 x、z 的奇偶直接映射 4 格；每条线程一份、跨批不清）各自会不会命中，另在
`ParallelBlockView` 每个方法入口计数，测完按刻平均后打印。7 线程，预热 200 + 1000 刻（chase 50 + 400）。

### 37.2 读了多少次、命中多少

```text
READ-STATS scene=pasture-500 threads=7 reads/tick=72023 inworld/tick=72022 unloaded/tick=0 hit1=91.14% lru2=99.17% noswap2=99.13% dm4=99.60%
PBV-CALLS scene=pasture-500 total/tick=59156 block_state=42222 fluid_state=5024 min_y=1918 game_time=1752 is_loaded=1588 max_y=1415 for_each_player=1317
READ-STATS scene=tower-3x3 threads=7 reads/tick=84476 inworld/tick=84474 unloaded/tick=0 hit1=79.32% lru2=98.73% noswap2=98.63% dm4=100.00%
PBV-CALLS scene=tower-3x3 total/tick=72403 block_state=63614 fluid_state=1437 game_time=1228 min_y=1092 is_loaded=916 for_each_player=879
READ-STATS scene=chase-obstacles threads=7 reads/tick=38519 inworld/tick=38519 unloaded/tick=0 hit1=93.66% lru2=98.23% noswap2=98.19% dm4=99.01%
PBV-CALLS scene=chase-obstacles total/tick=38333 block_state=23771 is_loaded=6613 fluid_state=1862 min_y=744 game_time=625 difficulty=546
```

（`READ-STATS` 去掉了行尾几个没用上的字段，`PBV-CALLS` 只抄了前几项。）`/usr/bin/sample` 采 1 线程 pasture（两项改动之后的版本），实体线程上除去
等待的样本里 `WorldReads::block_state` 整条（含调色板解码）约占 11%。反汇编确认改后每实体那一层的
`block_state` 是 `ldr x0, [x0]` 加一条直接 `b` 到 `WorldReads::block_state`。

### 37.3 起点上的测量

```text
game-base round=1 load=10.73 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27534413 cyc/tick=7417837 entity p50=0.458ms p95=0.511ms compute p50=0.333ms p95=0.368ms commit p50=0.126ms p95=0.147ms
game-base round=1 load=10.73 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55685419 cyc/tick=15231354 entity p50=1.266ms p95=1.338ms compute p50=0.587ms p95=0.624ms commit p50=0.676ms p95=0.733ms
game-base round=1 load=10.73 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23027926 cyc/tick=4928751 entity p50=0.407ms p95=0.631ms compute p50=0.351ms p95=0.565ms commit p50=0.060ms p95=0.079ms
game-base round=2 load=10.73 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27748850 cyc/tick=7810327 entity p50=0.478ms p95=0.514ms compute p50=0.353ms p95=0.373ms commit p50=0.126ms p95=0.148ms
game-base round=2 load=10.73 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55772309 cyc/tick=15662701 entity p50=1.283ms p95=1.352ms compute p50=0.607ms p95=0.652ms commit p50=0.675ms p95=0.719ms
game-base round=2 load=10.67 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23000970 cyc/tick=5228502 entity p50=0.418ms p95=0.643ms compute p50=0.360ms p95=0.577ms commit p50=0.061ms p95=0.080ms
game-base round=1 load=10.67 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=28092425 cyc/tick=7759548 entity p50=0.523ms p95=0.581ms compute p50=0.397ms p95=0.436ms commit p50=0.126ms p95=0.154ms
game-base round=1 load=10.67 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=29138591 cyc/tick=8347335 entity p50=0.589ms p95=0.626ms compute p50=0.402ms p95=0.428ms commit p50=0.187ms p95=0.207ms
game-base round=1 load=10.67 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19939651 cyc/tick=5088341 entity p50=0.417ms p95=0.649ms compute p50=0.357ms p95=0.595ms commit p50=0.060ms p95=0.076ms
game-base round=1 load=10.67 scene=pasture-500 threads=0 defaults=false alive=500 spread=18.7 digest=2e992ee7e8c177fa insn/tick=32167319 cyc/tick=7104301 entity p50=1.747ms p95=2.052ms compute p50=1.747ms p95=2.052ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=10.06 scene=tower-3x3 threads=0 defaults=false alive=350 spread=7.1 digest=29660aaeb544866b insn/tick=675251039 cyc/tick=167355414 entity p50=42.794ms p95=45.259ms compute p50=42.794ms p95=45.259ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=6.67 scene=chase-obstacles threads=0 defaults=false alive=199 spread=44.9 digest=1b69b73b0080b5b1 insn/tick=12712128 cyc/tick=2510566 entity p50=0.579ms p95=0.834ms compute p50=0.579ms p95=0.834ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=6.67 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27495568 cyc/tick=6773139 entity p50=0.934ms p95=0.978ms compute p50=0.835ms p95=0.877ms commit p50=0.098ms p95=0.115ms
game-base round=1 load=6.67 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55219114 cyc/tick=13133524 entity p50=2.017ms p95=2.657ms compute p50=1.404ms p95=1.969ms commit p50=0.611ms p95=0.711ms
game-base round=1 load=6.67 scene=chase-obstacles threads=2 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22865834 cyc/tick=4519958 entity p50=0.630ms p95=0.926ms compute p50=0.585ms p95=0.884ms commit p50=0.044ms p95=0.060ms
```

### 37.4 交替对照的原始行

1 条实体线程，四轮：

```text
game-base round=1 load=8.41 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26982704 cyc/tick=5277763 entity p50=1.300ms p95=1.376ms compute p50=1.206ms p95=1.273ms commit p50=0.095ms p95=0.108ms
game-a round=1 load=8.41 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26879313 cyc/tick=5241442 entity p50=1.295ms p95=1.364ms compute p50=1.198ms p95=1.263ms commit p50=0.096ms p95=0.111ms
game-final round=1 load=8.06 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26943780 cyc/tick=5178052 entity p50=1.276ms p95=1.340ms compute p50=1.186ms p95=1.243ms commit p50=0.091ms p95=0.105ms
game-base round=1 load=8.06 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54810834 cyc/tick=10996597 entity p50=2.726ms p95=2.850ms compute p50=2.114ms p95=2.222ms commit p50=0.610ms p95=0.651ms
game-a round=1 load=7.57 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54337514 cyc/tick=11187360 entity p50=2.777ms p95=2.893ms compute p50=2.171ms p95=2.270ms commit p50=0.604ms p95=0.653ms
game-final round=1 load=7.13 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54190260 cyc/tick=10812793 entity p50=2.678ms p95=2.787ms compute p50=2.063ms p95=2.159ms commit p50=0.613ms p95=0.648ms
game-base round=1 load=7.13 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22748579 cyc/tick=4143253 entity p50=0.989ms p95=1.519ms compute p50=0.945ms p95=1.478ms commit p50=0.042ms p95=0.058ms
game-a round=1 load=7.13 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22801754 cyc/tick=4212657 entity p50=0.999ms p95=1.570ms compute p50=0.958ms p95=1.519ms commit p50=0.043ms p95=0.058ms
game-final round=1 load=6.88 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22717549 cyc/tick=4109066 entity p50=0.982ms p95=1.511ms compute p50=0.935ms p95=1.470ms commit p50=0.042ms p95=0.055ms
game-a round=2 load=6.88 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26884438 cyc/tick=5206439 entity p50=1.283ms p95=1.363ms compute p50=1.190ms p95=1.262ms commit p50=0.092ms p95=0.107ms
game-final round=2 load=6.88 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26811286 cyc/tick=5161147 entity p50=1.278ms p95=1.337ms compute p50=1.185ms p95=1.239ms commit p50=0.091ms p95=0.104ms
game-base round=2 load=6.88 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27075006 cyc/tick=5468923 entity p50=1.333ms p95=1.575ms compute p50=1.236ms p95=1.417ms commit p50=0.096ms p95=0.156ms
game-a round=2 load=6.41 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54257263 cyc/tick=10851537 entity p50=2.677ms p95=2.889ms compute p50=2.067ms p95=2.253ms commit p50=0.607ms p95=0.671ms
game-final round=2 load=6.41 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54286940 cyc/tick=10960856 entity p50=2.711ms p95=2.920ms compute p50=2.091ms p95=2.235ms commit p50=0.618ms p95=0.701ms
game-base round=2 load=6.13 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54753764 cyc/tick=10921701 entity p50=2.711ms p95=2.815ms compute p50=2.101ms p95=2.195ms commit p50=0.607ms p95=0.639ms
game-a round=2 load=5.72 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22821046 cyc/tick=4184530 entity p50=0.992ms p95=1.552ms compute p50=0.951ms p95=1.507ms commit p50=0.042ms p95=0.055ms
game-final round=2 load=5.72 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22718953 cyc/tick=4141577 entity p50=0.993ms p95=1.532ms compute p50=0.950ms p95=1.498ms commit p50=0.043ms p95=0.057ms
game-base round=2 load=5.72 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22767306 cyc/tick=4135884 entity p50=0.983ms p95=1.521ms compute p50=0.941ms p95=1.477ms commit p50=0.042ms p95=0.056ms
game-final round=3 load=5.72 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26800679 cyc/tick=5176768 entity p50=1.274ms p95=1.347ms compute p50=1.183ms p95=1.248ms commit p50=0.091ms p95=0.105ms
game-base round=3 load=5.72 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26984097 cyc/tick=5308693 entity p50=1.313ms p95=1.373ms compute p50=1.219ms p95=1.273ms commit p50=0.093ms p95=0.108ms
game-a round=3 load=5.42 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26994778 cyc/tick=5228254 entity p50=1.291ms p95=1.355ms compute p50=1.196ms p95=1.256ms commit p50=0.094ms p95=0.107ms
game-final round=3 load=5.42 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54170907 cyc/tick=10931859 entity p50=2.710ms p95=2.828ms compute p50=2.087ms p95=2.190ms commit p50=0.620ms p95=0.661ms
game-base round=3 load=5.31 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54796763 cyc/tick=10974111 entity p50=2.722ms p95=2.839ms compute p50=2.106ms p95=2.208ms commit p50=0.613ms p95=0.656ms
game-a round=3 load=5.31 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54287782 cyc/tick=11117567 entity p50=2.759ms p95=2.934ms compute p50=2.153ms p95=2.298ms commit p50=0.603ms p95=0.670ms
game-final round=3 load=5.20 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22719823 cyc/tick=4135778 entity p50=0.989ms p95=1.513ms compute p50=0.945ms p95=1.472ms commit p50=0.042ms p95=0.056ms
game-base round=3 load=5.20 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22779598 cyc/tick=4156426 entity p50=0.993ms p95=1.528ms compute p50=0.952ms p95=1.490ms commit p50=0.043ms p95=0.059ms
game-a round=3 load=5.20 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22782422 cyc/tick=4139336 entity p50=0.991ms p95=1.528ms compute p50=0.942ms p95=1.488ms commit p50=0.042ms p95=0.055ms
game-base round=4 load=5.20 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26987804 cyc/tick=5282041 entity p50=1.304ms p95=1.368ms compute p50=1.213ms p95=1.268ms commit p50=0.092ms p95=0.105ms
game-a round=4 load=5.20 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26882164 cyc/tick=5230601 entity p50=1.294ms p95=1.353ms compute p50=1.203ms p95=1.255ms commit p50=0.092ms p95=0.107ms
game-final round=4 load=5.11 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26808688 cyc/tick=5182813 entity p50=1.274ms p95=1.360ms compute p50=1.182ms p95=1.260ms commit p50=0.091ms p95=0.109ms
game-base round=4 load=5.11 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55333454 cyc/tick=11115525 entity p50=2.748ms p95=2.900ms compute p50=2.133ms p95=2.258ms commit p50=0.612ms p95=0.669ms
game-a round=4 load=4.86 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54296163 cyc/tick=11384389 entity p50=2.826ms p95=2.988ms compute p50=2.215ms p95=2.353ms commit p50=0.605ms p95=0.659ms
game-final round=4 load=4.86 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54196701 cyc/tick=10933702 entity p50=2.701ms p95=2.911ms compute p50=2.086ms p95=2.225ms commit p50=0.612ms p95=0.681ms
game-base round=4 load=5.19 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22765111 cyc/tick=4127025 entity p50=0.984ms p95=1.516ms compute p50=0.942ms p95=1.479ms commit p50=0.042ms p95=0.057ms
game-a round=4 load=5.19 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22756185 cyc/tick=4161413 entity p50=0.987ms p95=1.533ms compute p50=0.945ms p95=1.495ms commit p50=0.042ms p95=0.055ms
game-final round=4 load=5.19 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22718002 cyc/tick=4141630 entity p50=0.987ms p95=1.535ms compute p50=0.941ms p95=1.490ms commit p50=0.042ms p95=0.055ms
```

7 条实体线程，四轮：

```text
game-base round=1 load=5.19 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27591595 cyc/tick=7942360 entity p50=0.474ms p95=0.509ms compute p50=0.343ms p95=0.371ms commit p50=0.130ms p95=0.148ms
game-a round=1 load=5.33 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27393782 cyc/tick=7454423 entity p50=0.454ms p95=0.488ms compute p50=0.323ms p95=0.347ms commit p50=0.129ms p95=0.148ms
game-final round=1 load=5.33 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27261154 cyc/tick=7099047 entity p50=0.436ms p95=0.472ms compute p50=0.306ms p95=0.331ms commit p50=0.129ms p95=0.148ms
game-base round=1 load=5.33 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55948336 cyc/tick=16043332 entity p50=1.252ms p95=1.339ms compute p50=0.607ms p95=0.655ms commit p50=0.644ms p95=0.702ms
game-a round=1 load=5.33 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55496505 cyc/tick=16259413 entity p50=1.270ms p95=1.339ms compute p50=0.621ms p95=0.670ms commit p50=0.643ms p95=0.702ms
game-final round=1 load=5.33 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55119242 cyc/tick=15444696 entity p50=1.246ms p95=1.354ms compute p50=0.586ms p95=0.642ms commit p50=0.657ms p95=0.729ms
game-base round=1 load=5.39 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23099095 cyc/tick=5191308 entity p50=0.407ms p95=0.625ms compute p50=0.349ms p95=0.560ms commit p50=0.060ms p95=0.078ms
game-a round=1 load=5.39 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23065441 cyc/tick=5180862 entity p50=0.414ms p95=0.629ms compute p50=0.354ms p95=0.558ms commit p50=0.060ms p95=0.079ms
game-final round=1 load=5.39 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22994716 cyc/tick=5015073 entity p50=0.408ms p95=0.632ms compute p50=0.348ms p95=0.574ms commit p50=0.060ms p95=0.077ms
game-a round=2 load=5.39 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27393943 cyc/tick=7794934 entity p50=0.472ms p95=0.519ms compute p50=0.343ms p95=0.372ms commit p50=0.129ms p95=0.150ms
game-final round=2 load=5.39 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27301123 cyc/tick=6847471 entity p50=0.434ms p95=0.464ms compute p50=0.305ms p95=0.326ms commit p50=0.128ms p95=0.146ms
game-base round=2 load=5.39 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27414668 cyc/tick=7186577 entity p50=0.448ms p95=0.480ms compute p50=0.318ms p95=0.345ms commit p50=0.130ms p95=0.149ms
game-a round=2 load=5.39 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55565337 cyc/tick=16247326 entity p50=1.280ms p95=1.362ms compute p50=0.620ms p95=0.666ms commit p50=0.656ms p95=0.716ms
game-final round=2 load=5.52 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55181058 cyc/tick=15226165 entity p50=1.230ms p95=1.323ms compute p50=0.575ms p95=0.632ms commit p50=0.652ms p95=0.714ms
game-base round=2 load=5.52 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55827459 cyc/tick=15651368 entity p50=1.236ms p95=1.311ms compute p50=0.594ms p95=0.644ms commit p50=0.639ms p95=0.684ms
game-a round=2 load=5.52 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23040752 cyc/tick=5040961 entity p50=0.412ms p95=0.638ms compute p50=0.351ms p95=0.575ms commit p50=0.062ms p95=0.081ms
game-final round=2 load=5.52 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22989737 cyc/tick=5115546 entity p50=0.410ms p95=0.625ms compute p50=0.350ms p95=0.560ms commit p50=0.061ms p95=0.079ms
game-base round=2 load=5.52 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23064765 cyc/tick=5080900 entity p50=0.409ms p95=0.634ms compute p50=0.351ms p95=0.566ms commit p50=0.061ms p95=0.080ms
game-final round=3 load=5.52 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27309638 cyc/tick=7635258 entity p50=0.477ms p95=0.530ms compute p50=0.354ms p95=0.385ms commit p50=0.122ms p95=0.149ms
game-base round=3 load=5.52 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27425975 cyc/tick=7295230 entity p50=0.454ms p95=0.491ms compute p50=0.325ms p95=0.349ms commit p50=0.129ms p95=0.149ms
game-a round=3 load=5.23 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27389029 cyc/tick=7451116 entity p50=0.455ms p95=0.491ms compute p50=0.323ms p95=0.345ms commit p50=0.132ms p95=0.152ms
game-final round=3 load=5.23 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55176584 cyc/tick=15150612 entity p50=1.226ms p95=1.327ms compute p50=0.574ms p95=0.621ms commit p50=0.652ms p95=0.717ms
game-base round=3 load=5.23 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55759766 cyc/tick=15448405 entity p50=1.236ms p95=1.311ms compute p50=0.589ms p95=0.636ms commit p50=0.645ms p95=0.691ms
game-a round=3 load=5.23 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55261269 cyc/tick=15798388 entity p50=1.264ms p95=1.334ms compute p50=0.603ms p95=0.646ms commit p50=0.660ms p95=0.709ms
game-final round=3 load=5.46 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22987851 cyc/tick=5114690 entity p50=0.411ms p95=0.628ms compute p50=0.354ms p95=0.562ms commit p50=0.061ms p95=0.080ms
game-base round=3 load=5.46 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23050650 cyc/tick=5153259 entity p50=0.415ms p95=0.636ms compute p50=0.355ms p95=0.574ms commit p50=0.061ms p95=0.086ms
game-a round=3 load=5.46 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23054859 cyc/tick=5212364 entity p50=0.416ms p95=0.644ms compute p50=0.360ms p95=0.579ms commit p50=0.060ms p95=0.078ms
game-base round=4 load=5.46 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27518198 cyc/tick=7335701 entity p50=0.459ms p95=0.493ms compute p50=0.326ms p95=0.357ms commit p50=0.131ms p95=0.149ms
game-a round=4 load=5.46 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27381407 cyc/tick=7477894 entity p50=0.462ms p95=0.504ms compute p50=0.333ms p95=0.360ms commit p50=0.130ms p95=0.153ms
game-final round=4 load=5.46 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27304622 cyc/tick=7042362 entity p50=0.442ms p95=0.473ms compute p50=0.311ms p95=0.332ms commit p50=0.130ms p95=0.148ms
game-base round=4 load=5.46 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55672058 cyc/tick=15362988 entity p50=1.232ms p95=1.316ms compute p50=0.583ms p95=0.630ms commit p50=0.645ms p95=0.708ms
game-a round=4 load=5.46 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55437752 cyc/tick=16112188 entity p50=1.277ms p95=1.359ms compute p50=0.623ms p95=0.675ms commit p50=0.650ms p95=0.714ms
game-final round=4 load=5.82 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55318192 cyc/tick=15728509 entity p50=1.257ms p95=1.329ms compute p50=0.601ms p95=0.644ms commit p50=0.654ms p95=0.710ms
game-base round=4 load=5.82 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23053879 cyc/tick=5085376 entity p50=0.412ms p95=0.635ms compute p50=0.353ms p95=0.568ms commit p50=0.061ms p95=0.080ms
game-a round=4 load=5.82 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23075600 cyc/tick=5172360 entity p50=0.416ms p95=0.636ms compute p50=0.358ms p95=0.573ms commit p50=0.061ms p95=0.078ms
game-final round=4 load=5.82 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22976408 cyc/tick=4908032 entity p50=0.405ms p95=0.625ms compute p50=0.347ms p95=0.560ms commit p50=0.061ms p95=0.079ms
```

`BENCH_SERVER_DEFAULTS=1`，7 条实体线程，两轮：

```text
game-base round=1 load=5.82 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=28229030 cyc/tick=8099623 entity p50=0.535ms p95=0.586ms compute p50=0.412ms p95=0.454ms commit p50=0.127ms p95=0.153ms
game-a round=1 load=5.82 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=28049186 cyc/tick=7799823 entity p50=0.531ms p95=0.580ms compute p50=0.396ms p95=0.434ms commit p50=0.136ms p95=0.163ms
game-final round=1 load=5.82 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=27896341 cyc/tick=7403907 entity p50=0.508ms p95=0.562ms compute p50=0.375ms p95=0.418ms commit p50=0.134ms p95=0.155ms
game-base round=1 load=5.91 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=29107866 cyc/tick=8541881 entity p50=0.588ms p95=0.637ms compute p50=0.407ms p95=0.437ms commit p50=0.179ms p95=0.223ms
game-a round=1 load=5.91 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=28858007 cyc/tick=7786571 entity p50=0.558ms p95=0.595ms compute p50=0.374ms p95=0.402ms commit p50=0.181ms p95=0.219ms
game-final round=1 load=5.91 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=28723788 cyc/tick=7720264 entity p50=0.553ms p95=0.599ms compute p50=0.370ms p95=0.402ms commit p50=0.181ms p95=0.221ms
game-base round=1 load=5.91 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19914763 cyc/tick=4660988 entity p50=0.397ms p95=0.635ms compute p50=0.335ms p95=0.567ms commit p50=0.059ms p95=0.075ms
game-a round=1 load=5.91 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19898171 cyc/tick=4686497 entity p50=0.389ms p95=0.620ms compute p50=0.332ms p95=0.565ms commit p50=0.057ms p95=0.074ms
game-final round=1 load=5.91 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19887585 cyc/tick=4791506 entity p50=0.401ms p95=0.624ms compute p50=0.346ms p95=0.572ms commit p50=0.058ms p95=0.076ms
game-a round=2 load=5.91 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=28035045 cyc/tick=7503523 entity p50=0.512ms p95=0.559ms compute p50=0.383ms p95=0.422ms commit p50=0.130ms p95=0.152ms
game-final round=2 load=5.91 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=27920375 cyc/tick=7269846 entity p50=0.500ms p95=0.545ms compute p50=0.370ms p95=0.406ms commit p50=0.131ms p95=0.155ms
game-base round=2 load=5.91 scene=pasture-500 threads=7 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=28093890 cyc/tick=8134467 entity p50=0.540ms p95=0.589ms compute p50=0.410ms p95=0.449ms commit p50=0.130ms p95=0.153ms
game-a round=2 load=5.76 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=28860827 cyc/tick=8150103 entity p50=0.567ms p95=0.600ms compute p50=0.397ms p95=0.423ms commit p50=0.170ms p95=0.186ms
game-final round=2 load=5.76 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=28767914 cyc/tick=8200827 entity p50=0.578ms p95=0.624ms compute p50=0.392ms p95=0.420ms commit p50=0.183ms p95=0.233ms
game-base round=2 load=5.76 scene=tower-3x3 threads=7 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=29147102 cyc/tick=8277773 entity p50=0.581ms p95=0.622ms compute p50=0.396ms p95=0.424ms commit p50=0.182ms p95=0.224ms
game-a round=2 load=5.76 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19900366 cyc/tick=4702909 entity p50=0.399ms p95=0.627ms compute p50=0.342ms p95=0.568ms commit p50=0.059ms p95=0.076ms
game-final round=2 load=5.76 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19877921 cyc/tick=4822912 entity p50=0.401ms p95=0.628ms compute p50=0.342ms p95=0.575ms commit p50=0.058ms p95=0.076ms
game-base round=2 load=5.76 scene=chase-obstacles threads=7 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19912655 cyc/tick=5032983 entity p50=0.411ms p95=0.633ms compute p50=0.352ms p95=0.582ms commit p50=0.058ms p95=0.076ms
```

被否掉的几个写法（和同一轮的基点、两区块版本交替；`game-c1` 是开发时的两区块版本，代码和 `game-a` 相同；
`game-c1b` 未命中段不内联，`game-c1n` 第二格命中不换位，`game-c14` 两区块加调色板查表乘法；`ab-c1b`、
`ab-c14` 是 7 线程，`ab-c1n-t1` 是 1 线程）：

```text
# ab-c1b
game-base round=1 load=9.00 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27494882 cyc/tick=7656669 entity p50=0.477ms p95=0.516ms compute p50=0.346ms p95=0.371ms commit p50=0.131ms p95=0.152ms
game-c1 round=1 load=9.00 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27375902 cyc/tick=7378744 entity p50=0.442ms p95=0.477ms compute p50=0.323ms p95=0.348ms commit p50=0.117ms p95=0.138ms
game-c1b round=1 load=9.00 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27523253 cyc/tick=7596378 entity p50=0.460ms p95=0.492ms compute p50=0.327ms p95=0.355ms commit p50=0.131ms p95=0.148ms
game-base round=1 load=9.00 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55843636 cyc/tick=15687312 entity p50=1.244ms p95=1.312ms compute p50=0.597ms p95=0.641ms commit p50=0.643ms p95=0.695ms
game-c1 round=1 load=8.92 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55491579 cyc/tick=15830023 entity p50=1.269ms p95=1.353ms compute p50=0.605ms p95=0.654ms commit p50=0.661ms p95=0.724ms
game-c1b round=1 load=8.92 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55419116 cyc/tick=16121105 entity p50=1.271ms p95=1.351ms compute p50=0.620ms p95=0.670ms commit p50=0.646ms p95=0.710ms
game-base round=1 load=8.92 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23030430 cyc/tick=4939506 entity p50=0.405ms p95=0.631ms compute p50=0.349ms p95=0.563ms commit p50=0.061ms p95=0.079ms
game-c1 round=1 load=8.92 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23037827 cyc/tick=5013858 entity p50=0.414ms p95=0.632ms compute p50=0.358ms p95=0.570ms commit p50=0.059ms p95=0.078ms
game-c1b round=1 load=8.92 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23065244 cyc/tick=5066599 entity p50=0.409ms p95=0.637ms compute p50=0.353ms p95=0.569ms commit p50=0.060ms p95=0.079ms
game-c1 round=2 load=8.92 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27372201 cyc/tick=7248431 entity p50=0.457ms p95=0.492ms compute p50=0.321ms p95=0.347ms commit p50=0.133ms p95=0.154ms
game-c1b round=2 load=8.92 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27474914 cyc/tick=7776301 entity p50=0.470ms p95=0.503ms compute p50=0.340ms p95=0.365ms commit p50=0.129ms p95=0.148ms
game-base round=2 load=8.28 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27477506 cyc/tick=7479898 entity p50=0.469ms p95=0.503ms compute p50=0.336ms p95=0.363ms commit p50=0.132ms p95=0.152ms
game-c1 round=2 load=8.28 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55213699 cyc/tick=15681046 entity p50=1.254ms p95=1.340ms compute p50=0.598ms p95=0.652ms commit p50=0.652ms p95=0.710ms
game-c1b round=2 load=8.28 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55409988 cyc/tick=16036760 entity p50=1.271ms p95=1.366ms compute p50=0.618ms p95=0.667ms commit p50=0.649ms p95=0.719ms
game-base round=2 load=8.28 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55842214 cyc/tick=15697127 entity p50=1.249ms p95=1.331ms compute p50=0.600ms p95=0.647ms commit p50=0.650ms p95=0.705ms
game-c1 round=2 load=8.34 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23026556 cyc/tick=5027225 entity p50=0.415ms p95=0.638ms compute p50=0.355ms p95=0.574ms commit p50=0.062ms p95=0.082ms
game-c1b round=2 load=8.34 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23087352 cyc/tick=5070593 entity p50=0.410ms p95=0.635ms compute p50=0.352ms p95=0.575ms commit p50=0.061ms p95=0.078ms
game-base round=2 load=8.34 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23027638 cyc/tick=5090297 entity p50=0.410ms p95=0.628ms compute p50=0.351ms p95=0.565ms commit p50=0.060ms p95=0.081ms
game-c1b round=3 load=8.34 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27447402 cyc/tick=8050838 entity p50=0.496ms p95=0.533ms compute p50=0.362ms p95=0.386ms commit p50=0.131ms p95=0.153ms
game-base round=3 load=8.34 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27458878 cyc/tick=7119512 entity p50=0.454ms p95=0.492ms compute p50=0.320ms p95=0.345ms commit p50=0.133ms p95=0.151ms
game-c1 round=3 load=8.34 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27339335 cyc/tick=7194370 entity p50=0.448ms p95=0.492ms compute p50=0.323ms p95=0.352ms commit p50=0.123ms p95=0.148ms
game-c1b round=3 load=8.34 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55295817 cyc/tick=15749628 entity p50=1.261ms p95=1.334ms compute p50=0.607ms p95=0.657ms commit p50=0.648ms p95=0.706ms
game-base round=3 load=8.34 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55902105 cyc/tick=15981754 entity p50=1.262ms p95=1.351ms compute p50=0.613ms p95=0.667ms commit p50=0.647ms p95=0.710ms
game-c1 round=3 load=8.23 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55548718 cyc/tick=16272276 entity p50=1.308ms p95=1.438ms compute p50=0.631ms p95=0.698ms commit p50=0.678ms p95=0.759ms
game-c1b round=3 load=8.23 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23107875 cyc/tick=5269121 entity p50=0.415ms p95=0.637ms compute p50=0.359ms p95=0.566ms commit p50=0.061ms p95=0.081ms
game-base round=3 load=8.23 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23025940 cyc/tick=5003953 entity p50=0.411ms p95=0.631ms compute p50=0.351ms p95=0.562ms commit p50=0.062ms p95=0.080ms
game-c1 round=3 load=8.23 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23048130 cyc/tick=5041171 entity p50=0.418ms p95=0.653ms compute p50=0.358ms p95=0.594ms commit p50=0.062ms p95=0.083ms
game-base round=4 load=8.23 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27613015 cyc/tick=7888985 entity p50=0.493ms p95=0.552ms compute p50=0.369ms p95=0.409ms commit p50=0.126ms p95=0.152ms
game-c1 round=4 load=8.23 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27392737 cyc/tick=7407858 entity p50=0.451ms p95=0.495ms compute p50=0.331ms p95=0.355ms commit p50=0.120ms p95=0.145ms
game-c1b round=4 load=8.23 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27595222 cyc/tick=7799248 entity p50=0.468ms p95=0.505ms compute p50=0.336ms p95=0.361ms commit p50=0.130ms p95=0.148ms
game-base round=4 load=7.73 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55769699 cyc/tick=15714492 entity p50=1.273ms p95=1.354ms compute p50=0.602ms p95=0.651ms commit p50=0.668ms p95=0.730ms
game-c1 round=4 load=7.73 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55293125 cyc/tick=16158668 entity p50=1.275ms p95=1.346ms compute p50=0.625ms p95=0.670ms commit p50=0.647ms p95=0.706ms
game-c1b round=4 load=7.73 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55370972 cyc/tick=15871443 entity p50=1.268ms p95=1.369ms compute p50=0.608ms p95=0.673ms commit p50=0.653ms p95=0.727ms
game-base round=4 load=7.73 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23058658 cyc/tick=5087411 entity p50=0.413ms p95=0.631ms compute p50=0.354ms p95=0.570ms commit p50=0.062ms p95=0.082ms
game-c1 round=4 load=7.27 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23037538 cyc/tick=4981788 entity p50=0.410ms p95=0.628ms compute p50=0.352ms p95=0.563ms commit p50=0.062ms p95=0.082ms
game-c1b round=4 load=7.27 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23040177 cyc/tick=5273958 entity p50=0.419ms p95=0.646ms compute p50=0.358ms p95=0.573ms commit p50=0.063ms p95=0.081ms
# ab-c1n-t1
game-base round=1 load=7.69 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26997645 cyc/tick=5244226 entity p50=1.294ms p95=1.371ms compute p50=1.203ms p95=1.271ms commit p50=0.092ms p95=0.106ms
game-c1 round=1 load=7.69 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26881953 cyc/tick=5207629 entity p50=1.288ms p95=1.349ms compute p50=1.193ms p95=1.248ms commit p50=0.094ms p95=0.107ms
game-c1n round=1 load=7.16 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27045691 cyc/tick=5320870 entity p50=1.313ms p95=1.384ms compute p50=1.219ms p95=1.280ms commit p50=0.095ms p95=0.109ms
game-base round=1 load=7.16 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54827693 cyc/tick=11174146 entity p50=2.749ms p95=3.083ms compute p50=2.127ms p95=2.342ms commit p50=0.620ms p95=0.748ms
game-c1 round=1 load=6.91 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54275998 cyc/tick=11269112 entity p50=2.792ms p95=3.033ms compute p50=2.182ms p95=2.346ms commit p50=0.611ms p95=0.695ms
game-c1n round=1 load=6.91 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54536765 cyc/tick=11362625 entity p50=2.826ms p95=2.949ms compute p50=2.218ms p95=2.326ms commit p50=0.607ms p95=0.646ms
game-base round=1 load=6.43 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22769685 cyc/tick=4156361 entity p50=0.987ms p95=1.520ms compute p50=0.944ms p95=1.473ms commit p50=0.042ms p95=0.056ms
game-c1 round=1 load=6.43 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22755164 cyc/tick=4177759 entity p50=0.990ms p95=1.541ms compute p50=0.946ms p95=1.504ms commit p50=0.043ms p95=0.056ms
game-c1n round=1 load=6.43 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22859133 cyc/tick=4309843 entity p50=1.051ms p95=1.636ms compute p50=1.003ms p95=1.579ms commit p50=0.046ms p95=0.066ms
game-c1 round=2 load=6.43 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26898824 cyc/tick=5163456 entity p50=1.276ms p95=1.341ms compute p50=1.183ms p95=1.240ms commit p50=0.093ms p95=0.107ms
game-c1n round=2 load=6.24 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27046859 cyc/tick=5321286 entity p50=1.315ms p95=1.399ms compute p50=1.221ms p95=1.296ms commit p50=0.095ms p95=0.112ms
game-base round=2 load=6.24 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26987254 cyc/tick=5246896 entity p50=1.299ms p95=1.361ms compute p50=1.206ms p95=1.263ms commit p50=0.092ms p95=0.104ms
game-c1 round=2 load=6.24 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54279521 cyc/tick=11151954 entity p50=2.774ms p95=2.927ms compute p50=2.163ms p95=2.293ms commit p50=0.606ms p95=0.658ms
game-c1n round=2 load=5.90 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54444521 cyc/tick=11528899 entity p50=2.856ms p95=3.254ms compute p50=2.240ms p95=2.514ms commit p50=0.616ms p95=0.746ms
game-base round=2 load=5.75 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54787143 cyc/tick=11035493 entity p50=2.737ms p95=2.871ms compute p50=2.122ms p95=2.231ms commit p50=0.613ms p95=0.659ms
game-c1 round=2 load=5.75 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22755252 cyc/tick=4126762 entity p50=0.983ms p95=1.525ms compute p50=0.940ms p95=1.487ms commit p50=0.042ms p95=0.056ms
game-c1n round=2 load=5.45 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22858912 cyc/tick=4223981 entity p50=1.024ms p95=1.543ms compute p50=0.975ms p95=1.503ms commit p50=0.043ms p95=0.059ms
game-base round=2 load=5.45 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22889390 cyc/tick=4250574 entity p50=1.045ms p95=1.628ms compute p50=0.992ms p95=1.584ms commit p50=0.046ms p95=0.065ms
game-c1n round=3 load=5.45 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27043255 cyc/tick=5246656 entity p50=1.295ms p95=1.360ms compute p50=1.204ms p95=1.262ms commit p50=0.091ms p95=0.103ms
game-base round=3 load=5.45 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26983074 cyc/tick=5294619 entity p50=1.307ms p95=1.370ms compute p50=1.214ms p95=1.271ms commit p50=0.093ms p95=0.106ms
game-c1 round=3 load=5.45 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26882917 cyc/tick=5195274 entity p50=1.282ms p95=1.352ms compute p50=1.188ms p95=1.248ms commit p50=0.094ms p95=0.107ms
game-c1n round=3 load=5.17 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54523044 cyc/tick=11361901 entity p50=2.824ms p95=2.945ms compute p50=2.217ms p95=2.325ms commit p50=0.608ms p95=0.647ms
game-base round=3 load=5.17 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54799899 cyc/tick=11034710 entity p50=2.737ms p95=2.851ms compute p50=2.121ms p95=2.220ms commit p50=0.614ms p95=0.654ms
game-c1 round=3 load=5.08 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54316622 cyc/tick=10709196 entity p50=2.654ms p95=2.766ms compute p50=2.044ms p95=2.149ms commit p50=0.609ms p95=0.638ms
game-c1n round=3 load=4.83 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22858016 cyc/tick=4222021 entity p50=1.008ms p95=1.549ms compute p50=0.966ms p95=1.514ms commit p50=0.043ms p95=0.057ms
game-base round=3 load=4.83 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22767984 cyc/tick=4133945 entity p50=0.984ms p95=1.496ms compute p50=0.942ms p95=1.458ms commit p50=0.042ms p95=0.056ms
game-c1 round=3 load=4.83 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22760025 cyc/tick=4151940 entity p50=0.995ms p95=1.528ms compute p50=0.951ms p95=1.490ms commit p50=0.043ms p95=0.056ms
game-base round=4 load=4.83 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27073618 cyc/tick=5274287 entity p50=1.300ms p95=1.371ms compute p50=1.209ms p95=1.271ms commit p50=0.091ms p95=0.105ms
game-c1 round=4 load=4.83 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=26878774 cyc/tick=5174443 entity p50=1.283ms p95=1.341ms compute p50=1.190ms p95=1.241ms commit p50=0.092ms p95=0.108ms
game-c1n round=4 load=4.52 scene=pasture-500 threads=1 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27050781 cyc/tick=5282201 entity p50=1.301ms p95=1.379ms compute p50=1.208ms p95=1.278ms commit p50=0.093ms p95=0.106ms
game-base round=4 load=4.52 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55151529 cyc/tick=11054965 entity p50=2.738ms p95=2.889ms compute p50=2.121ms p95=2.248ms commit p50=0.613ms p95=0.664ms
game-c1 round=4 load=4.24 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54268703 cyc/tick=10716924 entity p50=2.645ms p95=2.855ms compute p50=2.037ms p95=2.184ms commit p50=0.609ms p95=0.675ms
game-c1n round=4 load=4.24 scene=tower-3x3 threads=1 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54543733 cyc/tick=11050583 entity p50=2.731ms p95=2.922ms compute p50=2.119ms p95=2.291ms commit p50=0.606ms p95=0.653ms
game-base round=4 load=4.06 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22768923 cyc/tick=4137900 entity p50=0.981ms p95=1.527ms compute p50=0.942ms p95=1.486ms commit p50=0.042ms p95=0.055ms
game-c1 round=4 load=4.06 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22757360 cyc/tick=4177753 entity p50=0.990ms p95=1.549ms compute p50=0.945ms p95=1.512ms commit p50=0.042ms p95=0.056ms
game-c1n round=4 load=4.06 scene=chase-obstacles threads=1 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22897478 cyc/tick=4185896 entity p50=0.997ms p95=1.556ms compute p50=0.953ms p95=1.519ms commit p50=0.042ms p95=0.057ms
# ab-c14
game-base round=1 load=6.39 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27519232 cyc/tick=7746590 entity p50=0.469ms p95=0.528ms compute p50=0.338ms p95=0.388ms commit p50=0.129ms p95=0.147ms
game-c1 round=1 load=6.39 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27364699 cyc/tick=7372201 entity p50=0.447ms p95=0.485ms compute p50=0.317ms p95=0.344ms commit p50=0.129ms p95=0.149ms
game-c14 round=1 load=6.39 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27665532 cyc/tick=7313157 entity p50=0.449ms p95=0.481ms compute p50=0.318ms p95=0.340ms commit p50=0.129ms p95=0.147ms
game-base round=1 load=6.39 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55655783 cyc/tick=15448167 entity p50=1.232ms p95=1.317ms compute p50=0.583ms p95=0.640ms commit p50=0.648ms p95=0.698ms
game-c1 round=1 load=6.39 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55483673 cyc/tick=15968255 entity p50=1.261ms p95=1.337ms compute p50=0.609ms p95=0.657ms commit p50=0.651ms p95=0.706ms
game-c14 round=1 load=6.52 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55593369 cyc/tick=15844162 entity p50=1.259ms p95=1.367ms compute p50=0.601ms p95=0.654ms commit p50=0.655ms p95=0.732ms
game-base round=1 load=6.52 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23103733 cyc/tick=5243356 entity p50=0.413ms p95=0.626ms compute p50=0.355ms p95=0.570ms commit p50=0.061ms p95=0.079ms
game-c1 round=1 load=6.52 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23057759 cyc/tick=5168301 entity p50=0.412ms p95=0.626ms compute p50=0.353ms p95=0.564ms commit p50=0.061ms p95=0.078ms
game-c14 round=1 load=6.52 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23261780 cyc/tick=5194050 entity p50=0.414ms p95=0.631ms compute p50=0.354ms p95=0.568ms commit p50=0.063ms p95=0.079ms
game-c1 round=2 load=6.52 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27361415 cyc/tick=7377098 entity p50=0.449ms p95=0.485ms compute p50=0.326ms p95=0.354ms commit p50=0.121ms p95=0.144ms
game-c14 round=2 load=6.52 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27729704 cyc/tick=7560017 entity p50=0.459ms p95=0.495ms compute p50=0.328ms p95=0.354ms commit p50=0.131ms p95=0.150ms
game-base round=2 load=6.52 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27471703 cyc/tick=7387982 entity p50=0.458ms p95=0.495ms compute p50=0.327ms p95=0.351ms commit p50=0.130ms p95=0.149ms
game-c1 round=2 load=6.07 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55417053 cyc/tick=16219491 entity p50=1.273ms p95=1.358ms compute p50=0.620ms p95=0.667ms commit p50=0.650ms p95=0.708ms
game-c14 round=2 load=6.07 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55875472 cyc/tick=16453403 entity p50=1.285ms p95=1.366ms compute p50=0.632ms p95=0.680ms commit p50=0.649ms p95=0.714ms
game-base round=2 load=6.07 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55780507 cyc/tick=15703635 entity p50=1.247ms p95=1.312ms compute p50=0.601ms p95=0.645ms commit p50=0.646ms p95=0.690ms
game-c1 round=2 load=6.23 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23035639 cyc/tick=5078373 entity p50=0.410ms p95=0.632ms compute p50=0.353ms p95=0.573ms commit p50=0.060ms p95=0.080ms
game-c14 round=2 load=6.23 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23220998 cyc/tick=5130775 entity p50=0.411ms p95=0.632ms compute p50=0.351ms p95=0.570ms commit p50=0.062ms p95=0.079ms
game-base round=2 load=6.23 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23024383 cyc/tick=5030483 entity p50=0.408ms p95=0.619ms compute p50=0.349ms p95=0.562ms commit p50=0.060ms p95=0.078ms
game-c14 round=3 load=6.23 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27717778 cyc/tick=7347326 entity p50=0.462ms p95=0.536ms compute p50=0.339ms p95=0.381ms commit p50=0.122ms p95=0.162ms
game-base round=3 load=6.23 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27529230 cyc/tick=7712005 entity p50=0.481ms p95=0.534ms compute p50=0.348ms p95=0.387ms commit p50=0.131ms p95=0.154ms
game-c1 round=3 load=6.23 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27451423 cyc/tick=7719486 entity p50=0.475ms p95=0.510ms compute p50=0.343ms p95=0.368ms commit p50=0.130ms p95=0.150ms
game-c14 round=3 load=6.23 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55809963 cyc/tick=16655622 entity p50=1.301ms p95=1.398ms compute p50=0.638ms p95=0.698ms commit p50=0.659ms p95=0.735ms
game-base round=3 load=6.23 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55781954 cyc/tick=15482477 entity p50=1.236ms p95=1.325ms compute p50=0.588ms p95=0.639ms commit p50=0.643ms p95=0.710ms
game-c1 round=3 load=5.81 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55200150 cyc/tick=15490094 entity p50=1.240ms p95=1.319ms compute p50=0.590ms p95=0.640ms commit p50=0.645ms p95=0.700ms
game-c14 round=3 load=5.81 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23204746 cyc/tick=5012511 entity p50=0.411ms p95=0.637ms compute p50=0.350ms p95=0.571ms commit p50=0.062ms p95=0.080ms
game-base round=3 load=5.81 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23037631 cyc/tick=5073918 entity p50=0.415ms p95=0.666ms compute p50=0.353ms p95=0.601ms commit p50=0.064ms p95=0.082ms
game-c1 round=3 load=5.81 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23038258 cyc/tick=5075139 entity p50=0.411ms p95=0.627ms compute p50=0.352ms p95=0.564ms commit p50=0.062ms p95=0.080ms
game-base round=4 load=5.81 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27542360 cyc/tick=7571225 entity p50=0.469ms p95=0.506ms compute p50=0.337ms p95=0.360ms commit p50=0.132ms p95=0.151ms
game-c1 round=4 load=5.81 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27352626 cyc/tick=7255643 entity p50=0.452ms p95=0.494ms compute p50=0.319ms p95=0.345ms commit p50=0.133ms p95=0.156ms
game-c14 round=4 load=5.81 scene=pasture-500 threads=7 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27725255 cyc/tick=7761811 entity p50=0.479ms p95=0.520ms compute p50=0.346ms p95=0.375ms commit p50=0.132ms p95=0.155ms
game-base round=4 load=5.81 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55779137 cyc/tick=15481169 entity p50=1.241ms p95=1.311ms compute p50=0.593ms p95=0.640ms commit p50=0.644ms p95=0.703ms
game-c1 round=4 load=5.74 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55397016 cyc/tick=15932904 entity p50=1.279ms p95=1.350ms compute p50=0.616ms p95=0.662ms commit p50=0.661ms p95=0.711ms
game-c14 round=4 load=5.74 scene=tower-3x3 threads=7 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55546170 cyc/tick=15684960 entity p50=1.260ms p95=1.336ms compute p50=0.599ms p95=0.647ms commit p50=0.658ms p95=0.715ms
game-base round=4 load=5.74 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23030143 cyc/tick=5044745 entity p50=0.420ms p95=0.640ms compute p50=0.360ms p95=0.580ms commit p50=0.061ms p95=0.082ms
game-c1 round=4 load=5.74 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23041855 cyc/tick=5149156 entity p50=0.418ms p95=0.651ms compute p50=0.363ms p95=0.582ms commit p50=0.063ms p95=0.084ms
game-c14 round=4 load=6.17 scene=chase-obstacles threads=7 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=23221695 cyc/tick=5354745 entity p50=0.428ms p95=0.660ms compute p50=0.365ms p95=0.592ms commit p50=0.062ms p95=0.083ms
```

### 37.5 chase 场景的精确驱动

起点上（基准没拨计划刻时钟）和最终版（拨了）各跑一遍 `BENCH_ENTITY_THREADS=0`：

```text
game-base round=1 load=5.01 scene=pasture-500 threads=0 defaults=false alive=500 spread=18.7 digest=2e992ee7e8c177fa insn/tick=32463925 cyc/tick=7212381 entity p50=1.745ms p95=2.089ms compute p50=1.745ms p95=2.089ms commit p50=0.000ms p95=0.000ms
game-final round=1 load=5.01 scene=pasture-500 threads=0 defaults=false alive=500 spread=18.6 digest=c7335581babe1d9a insn/tick=32158875 cyc/tick=7141283 entity p50=1.760ms p95=2.012ms compute p50=1.760ms p95=2.012ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=4.85 scene=tower-3x3 threads=0 defaults=false alive=350 spread=7.1 digest=29660aaeb544866b insn/tick=674742874 cyc/tick=166512238 entity p50=41.569ms p95=44.165ms compute p50=41.569ms p95=44.165ms commit p50=0.000ms p95=0.000ms
game-final round=1 load=3.99 scene=tower-3x3 threads=0 defaults=false alive=350 spread=7.2 digest=ffbacce518a6d250 insn/tick=687006895 cyc/tick=170859846 entity p50=43.167ms p95=46.957ms compute p50=43.167ms p95=46.957ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=3.36 scene=chase-obstacles threads=0 defaults=false alive=199 spread=44.9 digest=1b69b73b0080b5b1 insn/tick=12721219 cyc/tick=2534643 entity p50=0.585ms p95=0.847ms compute p50=0.585ms p95=0.847ms commit p50=0.000ms p95=0.000ms
game-final round=1 load=3.36 scene=chase-obstacles threads=0 defaults=false alive=200 spread=12.6 digest=e01af432979a08f1 insn/tick=29667860 cyc/tick=5718694 entity p50=1.420ms p95=2.021ms compute p50=1.420ms p95=2.021ms commit p50=0.000ms p95=0.000ms
```

### 37.6 并行驱动的 digest

基点和最终版，三个场景 × 7 条 / 2 条线程 × 两种配置共 12 组逐个相同（7 条线程的在上面的交替行里）：

```text
game-base round=1 load=5.76 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27254341 cyc/tick=6535684 entity p50=0.889ms p95=0.942ms compute p50=0.796ms p95=0.834ms commit p50=0.095ms p95=0.113ms
game-final round=1 load=5.76 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27186143 cyc/tick=6755083 entity p50=0.914ms p95=0.971ms compute p50=0.820ms p95=0.863ms commit p50=0.094ms p95=0.111ms
game-base round=1 load=5.46 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54977975 cyc/tick=12646804 entity p50=1.963ms p95=2.052ms compute p50=1.359ms p95=1.435ms commit p50=0.601ms p95=0.645ms
game-final round=1 load=5.46 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54453869 cyc/tick=12359160 entity p50=1.925ms p95=2.008ms compute p50=1.324ms p95=1.395ms commit p50=0.598ms p95=0.634ms
game-base round=1 load=5.18 scene=chase-obstacles threads=2 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22855869 cyc/tick=4469196 entity p50=0.617ms p95=0.908ms compute p50=0.572ms p95=0.857ms commit p50=0.045ms p95=0.062ms
game-final round=1 load=5.18 scene=chase-obstacles threads=2 defaults=false alive=200 spread=12.7 digest=9f1d910600fb5cf8 insn/tick=22825027 cyc/tick=4496483 entity p50=0.622ms p95=0.913ms compute p50=0.576ms p95=0.865ms commit p50=0.045ms p95=0.062ms
game-base round=1 load=5.18 scene=pasture-500 threads=2 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=27870294 cyc/tick=6688039 entity p50=0.924ms p95=1.012ms compute p50=0.827ms p95=0.902ms commit p50=0.096ms p95=0.111ms
game-final round=1 load=5.18 scene=pasture-500 threads=2 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=27882885 cyc/tick=6950111 entity p50=0.957ms p95=1.042ms compute p50=0.862ms p95=0.935ms commit p50=0.095ms p95=0.112ms
game-base round=1 load=5.18 scene=tower-3x3 threads=2 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=28694086 cyc/tick=6638948 entity p50=0.967ms p95=1.008ms compute p50=0.832ms p95=0.870ms commit p50=0.135ms p95=0.146ms
game-final round=1 load=5.18 scene=tower-3x3 threads=2 defaults=true alive=350 spread=7.1 digest=9fa19320b427effd insn/tick=28330055 cyc/tick=6527242 entity p50=0.954ms p95=0.993ms compute p50=0.817ms p95=0.852ms commit p50=0.137ms p95=0.147ms
game-base round=1 load=5.01 scene=chase-obstacles threads=2 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19661987 cyc/tick=4134555 entity p50=0.638ms p95=0.984ms compute p50=0.596ms p95=0.931ms commit p50=0.046ms p95=0.058ms
game-final round=1 load=5.01 scene=chase-obstacles threads=2 defaults=true alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 insn/tick=19667058 cyc/tick=4177966 entity p50=0.645ms p95=0.964ms compute p50=0.598ms p95=0.915ms commit p50=0.047ms p95=0.059ms
```

2 条线程补跑（`digest` 组只各跑了一次，pasture 的毫秒数高了 3%–4%，多跑几轮看是不是噪声）：

```text
game-base round=1 load=12.12 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27265929 cyc/tick=6743759 entity p50=0.933ms p95=0.982ms compute p50=0.834ms p95=0.875ms commit p50=0.097ms p95=0.115ms
game-final round=1 load=12.12 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27228153 cyc/tick=6736828 entity p50=0.928ms p95=0.979ms compute p50=0.831ms p95=0.871ms commit p50=0.096ms p95=0.115ms
game-base round=1 load=12.12 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55274549 cyc/tick=12785604 entity p50=2.003ms p95=2.103ms compute p50=1.388ms p95=1.474ms commit p50=0.616ms p95=0.656ms
game-final round=1 load=11.39 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54537008 cyc/tick=12637026 entity p50=1.989ms p95=2.092ms compute p50=1.373ms p95=1.454ms commit p50=0.615ms p95=0.661ms
game-final round=2 load=11.39 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27091877 cyc/tick=6613115 entity p50=0.910ms p95=0.965ms compute p50=0.816ms p95=0.859ms commit p50=0.094ms p95=0.110ms
game-base round=2 load=10.72 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27306268 cyc/tick=6685798 entity p50=0.919ms p95=0.980ms compute p50=0.823ms p95=0.871ms commit p50=0.096ms p95=0.116ms
game-final round=2 load=10.72 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54459936 cyc/tick=12613838 entity p50=1.977ms p95=2.130ms compute p50=1.362ms p95=1.459ms commit p50=0.613ms p95=0.680ms
game-base round=2 load=10.72 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54989240 cyc/tick=12782849 entity p50=1.988ms p95=2.169ms compute p50=1.377ms p95=1.484ms commit p50=0.608ms p95=0.694ms
game-base round=3 load=10.02 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27300580 cyc/tick=6659007 entity p50=0.912ms p95=0.984ms compute p50=0.815ms p95=0.865ms commit p50=0.097ms p95=0.125ms
game-final round=3 load=10.02 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27112150 cyc/tick=6765721 entity p50=0.920ms p95=0.982ms compute p50=0.824ms p95=0.873ms commit p50=0.097ms p95=0.115ms
game-base round=3 load=10.02 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54998767 cyc/tick=12695790 entity p50=1.970ms p95=2.121ms compute p50=1.368ms p95=1.469ms commit p50=0.599ms p95=0.673ms
game-final round=3 load=9.54 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54521344 cyc/tick=12618331 entity p50=1.959ms p95=2.067ms compute p50=1.357ms p95=1.443ms commit p50=0.600ms p95=0.652ms
game-final round=4 load=9.54 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27113565 cyc/tick=6739829 entity p50=0.926ms p95=0.978ms compute p50=0.830ms p95=0.873ms commit p50=0.096ms p95=0.114ms
game-base round=4 load=9.54 scene=pasture-500 threads=2 defaults=false alive=500 spread=19.0 digest=639de80c9ba21ac4 insn/tick=27346917 cyc/tick=6830217 entity p50=0.941ms p95=1.081ms compute p50=0.834ms p95=0.941ms commit p50=0.105ms p95=0.143ms
game-final round=4 load=9.17 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=54408107 cyc/tick=12532280 entity p50=1.956ms p95=2.213ms compute p50=1.346ms p95=1.548ms commit p50=0.608ms p95=0.696ms
game-base round=4 load=9.17 scene=tower-3x3 threads=2 defaults=false alive=350 spread=7.2 digest=bf7b94f64229a7f8 insn/tick=55049102 cyc/tick=12667532 entity p50=1.978ms p95=2.075ms compute p50=1.372ms p95=1.447ms commit p50=0.603ms p95=0.647ms
game-base round=1 load=8.68 scene=pasture-500 threads=2 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=27905446 cyc/tick=6992395 entity p50=0.976ms p95=1.173ms compute p50=0.875ms p95=1.034ms commit p50=0.101ms p95=0.149ms
game-final round=1 load=8.68 scene=pasture-500 threads=2 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=27723565 cyc/tick=6874989 entity p50=0.957ms p95=1.154ms compute p50=0.856ms p95=1.017ms commit p50=0.100ms p95=0.138ms
game-final round=2 load=8.68 scene=pasture-500 threads=2 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=27803648 cyc/tick=7081900 entity p50=0.990ms p95=1.162ms compute p50=0.887ms p95=1.017ms commit p50=0.102ms p95=0.147ms
game-base round=2 load=8.68 scene=pasture-500 threads=2 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=27967254 cyc/tick=6842768 entity p50=0.953ms p95=1.071ms compute p50=0.852ms p95=0.944ms commit p50=0.099ms p95=0.138ms
game-base round=3 load=8.30 scene=pasture-500 threads=2 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=27888006 cyc/tick=7071228 entity p50=0.984ms p95=1.101ms compute p50=0.884ms p95=0.978ms commit p50=0.099ms p95=0.143ms
game-final round=3 load=8.30 scene=pasture-500 threads=2 defaults=true alive=500 spread=19.3 digest=f72e67637a3c2162 insn/tick=27770257 cyc/tick=7010787 entity p50=0.972ms p95=1.089ms compute p50=0.875ms p95=0.972ms commit p50=0.097ms p95=0.125ms
```

### 37.7 整服

每行一次运行，按运行先后排；`insn` / `cyc` 是整个服务端进程（含启动生成和搭场景）的合计，实体两栏是场景
搭好以后、去掉第一份 5 秒报告、按刻数加权的 ms / 刻（`entity_compute` / `entity_commit` 子阶段）：

```text
loadtest-base run=1 load=3.42->3.31 insn=276803280757 cyc=72527662730 entity_compute=1.686 entity_commit=1.287 tick_total=8.829
loadtest-final run=2 load=3.31->4.41 insn=277166203880 cyc=71589996062 entity_compute=1.536 entity_commit=1.214 tick_total=8.321
loadtest-final run=3 load=4.46->3.57 insn=277148921214 cyc=70980173993 entity_compute=1.472 entity_commit=1.230 tick_total=7.960
loadtest-base run=4 load=3.57->3.98 insn=277703405020 cyc=66414628578 entity_compute=0.705 entity_commit=0.597 tick_total=3.461
```

### 37.8 验收

```text
[entity-oracle java]          ENTITY ORACLE: 163 cases, 3513 steps, 0 mismatches
[move-oracle java]            MOVE ORACLE: 116 cases, 0 mismatches
[machine java]                MACHINE RESULT: 0 mismatches
[natural-spawn java]          natural-spawn: 3173 cases, 0 mismatches
[mob-oracle java --show 2000] mob oracle: 241 mismatches（起点 700eebe63 同样 241，不一致清单逐行相同）
cache_diff 4000               合计：0 刻不一致（应为 0）
cache_diff 4000 immediate     合计：0 刻不一致（应为 0）
cargo fmt --all -- --check    exit 0
cargo clippy --locked --offline --workspace --all-targets   0 warnings
cargo test --locked --offline --workspace                   passed=6302 failed=0 ignored=71 suites=72
probe.sh 36700（exact）        PROBE RESULT 1028/1030（PROBE FAIL play: M2 sends handleHurtAnimation /
                               handlePlayerCombatEnter，Glider 收到 handleDamageEvent=1 handleHurtAnimation=1
                               handlePlayerCombatEnter=1）；重跑 PROBE RESULT 1028/1028 checks passed
probe.sh 36710（default）      PROBE RESULT 1028/1028 checks passed
```

## 38. 实体表生成当场可见、丢弃当场消失的测量（2026-12-07，分支 `entity-table-timing`）

`performance-optimizations.md` 第 61 节的原始数字。机器 14 核（10P + 4E），同机另有别的代理在编译、跑测试，
每行带当时的 1 分钟负载。`game-base` = 起点 `2d422b840`，`game-new` = 本分支（交替时是 `71f8920a8` 加上
`69979077a` 的改写，单代码生成单元那组是 `69979077a`）。

### 38.1 命令

```bash
# 同第 37.1 节；每个版本的测试二进制拷一份，奇数轮 base 先、偶数轮 new 先
cargo test --release -p mc-bamboo-game --lib --no-run
BENCH_SCENE=<pasture|tower|chase> BENCH_WARMUP=<200|50> BENCH_TICKS=<1000|400> BENCH_ENTITY_THREADS=<1|7|2|0> \
  [BENCH_SERVER_DEFAULTS=1] <mc_bamboo_game 测试二进制> entity_driver_scenes --ignored --nocapture --test-threads 1
# 单代码生成单元：两边都从同一个源码路径编（起点源码解在 target/agent-tmp/base-src，新版本把提交的 crates 解到同一处）
cargo test --release -p mc-bamboo-game --lib --no-run \
  --config 'profile.release.package.mc-bamboo-blocks.codegen-units=1' \
  --config 'profile.release.package.mc-bamboo-game.codegen-units=1'
```

### 38.2 缺省 16 个代码生成单元，交替 6 轮

```text
game-base round=1 load=7.82 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=26776744 cyc/tick=5222630 entity p50=1.288ms p95=1.389ms compute p50=1.196ms p95=1.284ms commit p50=0.092ms p95=0.112ms
game-new round=1 load=7.60 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27194933 cyc/tick=5290354 entity p50=1.309ms p95=1.413ms compute p50=1.215ms p95=1.310ms commit p50=0.092ms p95=0.112ms
game-base round=1 load=7.60 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54185694 cyc/tick=11747914 entity p50=2.937ms p95=3.241ms compute p50=2.300ms p95=2.515ms commit p50=0.635ms p95=0.747ms
game-new round=1 load=7.23 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54794977 cyc/tick=11006719 entity p50=2.730ms p95=2.983ms compute p50=2.114ms p95=2.294ms commit p50=0.615ms p95=0.703ms
game-base round=1 load=6.89 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22706935 cyc/tick=4133422 entity p50=0.984ms p95=1.530ms compute p50=0.941ms p95=1.478ms commit p50=0.043ms p95=0.056ms
game-new round=1 load=6.89 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22953461 cyc/tick=4188156 entity p50=1.000ms p95=1.532ms compute p50=0.960ms p95=1.489ms commit p50=0.042ms p95=0.057ms
game-new round=2 load=6.89 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27214064 cyc/tick=5314218 entity p50=1.314ms p95=1.430ms compute p50=1.222ms p95=1.321ms commit p50=0.092ms p95=0.114ms
game-base round=2 load=6.89 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=26785627 cyc/tick=5306185 entity p50=1.326ms p95=1.459ms compute p50=1.225ms p95=1.336ms commit p50=0.100ms p95=0.126ms
game-new round=2 load=6.89 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54858953 cyc/tick=11552641 entity p50=2.872ms p95=3.271ms compute p50=2.205ms p95=2.491ms commit p50=0.666ms p95=0.809ms
game-base round=2 load=6.66 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54193460 cyc/tick=11384140 entity p50=2.839ms p95=3.166ms compute p50=2.178ms p95=2.429ms commit p50=0.659ms p95=0.766ms
game-new round=2 load=6.37 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22946067 cyc/tick=4312160 entity p50=1.035ms p95=1.599ms compute p50=0.990ms p95=1.561ms commit p50=0.045ms p95=0.064ms
game-base round=2 load=6.37 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22719657 cyc/tick=4214758 entity p50=1.008ms p95=1.593ms compute p50=0.964ms p95=1.544ms commit p50=0.044ms p95=0.061ms
game-base round=3 load=6.37 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=26789821 cyc/tick=5602483 entity p50=1.399ms p95=1.673ms compute p50=1.283ms p95=1.496ms commit p50=0.115ms p95=0.179ms
game-new round=3 load=6.37 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27334423 cyc/tick=5544204 entity p50=1.383ms p95=1.623ms compute p50=1.277ms p95=1.461ms commit p50=0.104ms p95=0.167ms
game-base round=3 load=6.26 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54222716 cyc/tick=11867275 entity p50=2.979ms p95=3.356ms compute p50=2.315ms p95=2.574ms commit p50=0.664ms p95=0.795ms
game-new round=3 load=6.26 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54808396 cyc/tick=11485429 entity p50=2.877ms p95=3.238ms compute p50=2.219ms p95=2.458ms commit p50=0.661ms p95=0.796ms
game-base round=3 load=6.24 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22703548 cyc/tick=4269938 entity p50=1.036ms p95=1.571ms compute p50=0.984ms p95=1.524ms commit p50=0.046ms p95=0.068ms
game-new round=3 load=6.24 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22975058 cyc/tick=4353929 entity p50=1.081ms p95=1.643ms compute p50=1.025ms p95=1.600ms commit p50=0.048ms p95=0.076ms
game-new round=4 load=6.24 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27246450 cyc/tick=5645783 entity p50=1.448ms p95=1.618ms compute p50=1.325ms p95=1.456ms commit p50=0.118ms p95=0.169ms
game-base round=4 load=6.46 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27010768 cyc/tick=5448516 entity p50=1.367ms p95=1.611ms compute p50=1.263ms p95=1.441ms commit p50=0.103ms p95=0.159ms
game-new round=4 load=6.46 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54799673 cyc/tick=12859417 entity p50=3.299ms p95=4.711ms compute p50=2.466ms p95=3.611ms commit p50=0.828ms p95=1.019ms
game-base round=4 load=11.30 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54207363 cyc/tick=13716958 entity p50=3.509ms p95=5.243ms compute p50=2.662ms p95=3.945ms commit p50=0.851ms p95=1.123ms
game-new round=4 load=14.88 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23028691 cyc/tick=4846001 entity p50=1.187ms p95=2.703ms compute p50=1.125ms p95=2.451ms commit p50=0.063ms p95=0.124ms
game-base round=4 load=14.88 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22724382 cyc/tick=4761068 entity p50=1.184ms p95=3.306ms compute p50=1.120ms p95=2.988ms commit p50=0.062ms p95=0.171ms
game-base round=5 load=14.88 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=26800750 cyc/tick=6397942 entity p50=1.573ms p95=3.450ms compute p50=1.415ms p95=2.967ms commit p50=0.158ms p95=0.286ms
game-new round=5 load=16.73 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27233917 cyc/tick=6507238 entity p50=1.615ms p95=3.069ms compute p50=1.453ms p95=2.730ms commit p50=0.160ms p95=0.300ms
game-base round=5 load=16.73 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54199119 cyc/tick=13318831 entity p50=3.438ms p95=3.933ms compute p50=2.590ms p95=2.964ms commit p50=0.848ms p95=1.014ms
game-new round=5 load=18.28 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54783877 cyc/tick=12190346 entity p50=3.121ms p95=3.404ms compute p50=2.356ms p95=2.567ms commit p50=0.765ms p95=0.850ms
game-base round=5 load=17.61 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22706858 cyc/tick=4583358 entity p50=1.133ms p95=1.760ms compute p50=1.073ms p95=1.653ms commit p50=0.063ms p95=0.100ms
game-new round=5 load=17.61 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22930660 cyc/tick=4503265 entity p50=1.112ms p95=1.656ms compute p50=1.058ms p95=1.605ms commit p50=0.056ms p95=0.090ms
game-new round=6 load=17.61 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27226591 cyc/tick=6012847 entity p50=1.516ms p95=1.808ms compute p50=1.377ms p95=1.604ms commit p50=0.136ms p95=0.216ms
game-base round=6 load=17.61 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=26776628 cyc/tick=5652449 entity p50=1.420ms p95=1.686ms compute p50=1.299ms p95=1.523ms commit p50=0.119ms p95=0.173ms
game-new round=6 load=18.21 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54780957 cyc/tick=13103808 entity p50=3.292ms p95=6.085ms compute p50=2.460ms p95=4.882ms commit p50=0.824ms p95=1.528ms
game-base round=6 load=18.11 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54178406 cyc/tick=12645728 entity p50=3.234ms p95=3.492ms compute p50=2.469ms p95=2.675ms commit p50=0.758ms p95=0.844ms
game-new round=6 load=18.11 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23068717 cyc/tick=4477821 entity p50=1.107ms p95=1.647ms compute p50=1.053ms p95=1.596ms commit p50=0.052ms p95=0.080ms
game-base round=6 load=17.22 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22707301 cyc/tick=4371026 entity p50=1.066ms p95=1.614ms compute p50=1.014ms p95=1.558ms commit p50=0.050ms p95=0.078ms
game-base round=1 load=7.78 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27416587 cyc/tick=7945940 entity p50=0.493ms p95=0.534ms compute p50=0.361ms p95=0.391ms commit p50=0.132ms p95=0.155ms
game-new round=1 load=7.78 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27680823 cyc/tick=7525946 entity p50=0.476ms p95=0.526ms compute p50=0.344ms p95=0.378ms commit p50=0.132ms p95=0.159ms
game-base round=1 load=7.48 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55120439 cyc/tick=15436939 entity p50=1.293ms p95=1.411ms compute p50=0.595ms p95=0.643ms commit p50=0.697ms p95=0.784ms
game-new round=1 load=7.48 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55865141 cyc/tick=16576334 entity p50=1.332ms p95=1.450ms compute p50=0.649ms p95=0.704ms commit p50=0.681ms p95=0.760ms
game-base round=1 load=7.48 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23021751 cyc/tick=5519605 entity p50=0.457ms p95=0.680ms compute p50=0.389ms p95=0.611ms commit p50=0.066ms p95=0.092ms
game-new round=1 load=7.48 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23274423 cyc/tick=5409032 entity p50=0.444ms p95=0.659ms compute p50=0.380ms p95=0.596ms commit p50=0.063ms p95=0.085ms
game-new round=2 load=7.48 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27783461 cyc/tick=8047896 entity p50=0.526ms p95=0.640ms compute p50=0.387ms p95=0.470ms commit p50=0.137ms p95=0.180ms
game-base round=2 load=7.48 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27275885 cyc/tick=7370207 entity p50=0.480ms p95=0.579ms compute p50=0.349ms p95=0.424ms commit p50=0.129ms p95=0.176ms
game-new round=2 load=7.52 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55919031 cyc/tick=16638815 entity p50=1.340ms p95=1.565ms compute p50=0.651ms p95=0.741ms commit p50=0.691ms p95=0.840ms
game-base round=2 load=7.52 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55307744 cyc/tick=16630381 entity p50=1.341ms p95=1.454ms compute p50=0.655ms p95=0.710ms commit p50=0.684ms p95=0.772ms
game-new round=2 load=7.52 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23272380 cyc/tick=5307747 entity p50=0.428ms p95=0.639ms compute p50=0.368ms p95=0.576ms commit p50=0.060ms p95=0.088ms
game-base round=2 load=7.52 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23035447 cyc/tick=5345219 entity p50=0.443ms p95=0.683ms compute p50=0.381ms p95=0.614ms commit p50=0.065ms p95=0.092ms
game-base round=3 load=7.52 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27312938 cyc/tick=8217053 entity p50=0.539ms p95=0.638ms compute p50=0.396ms p95=0.477ms commit p50=0.141ms p95=0.181ms
game-new round=3 load=8.36 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27639897 cyc/tick=7775101 entity p50=0.514ms p95=0.594ms compute p50=0.373ms p95=0.434ms commit p50=0.138ms p95=0.175ms
game-base round=3 load=8.36 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55205180 cyc/tick=15870471 entity p50=1.315ms p95=1.465ms compute p50=0.610ms p95=0.698ms commit p50=0.707ms p95=0.798ms
game-new round=3 load=8.36 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55621444 cyc/tick=15718202 entity p50=1.303ms p95=1.656ms compute p50=0.608ms p95=0.828ms commit p50=0.691ms p95=0.818ms
game-base round=3 load=8.36 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23017172 cyc/tick=5415285 entity p50=0.451ms p95=0.683ms compute p50=0.385ms p95=0.618ms commit p50=0.063ms p95=0.087ms
game-new round=3 load=8.36 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23236167 cyc/tick=5492316 entity p50=0.445ms p95=0.681ms compute p50=0.383ms p95=0.617ms commit p50=0.061ms p95=0.095ms
game-new round=4 load=8.36 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27702926 cyc/tick=8072773 entity p50=0.541ms p95=0.747ms compute p50=0.394ms p95=0.579ms commit p50=0.144ms p95=0.190ms
game-base round=4 load=8.97 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27338509 cyc/tick=7771744 entity p50=0.516ms p95=0.706ms compute p50=0.373ms p95=0.526ms commit p50=0.142ms p95=0.197ms
game-new round=4 load=8.97 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55694794 cyc/tick=16496388 entity p50=1.363ms p95=1.688ms compute p50=0.640ms p95=0.835ms commit p50=0.726ms p95=0.860ms
game-base round=4 load=8.97 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55088634 cyc/tick=15992036 entity p50=1.300ms p95=1.489ms compute p50=0.617ms p95=0.681ms commit p50=0.686ms p95=0.810ms
game-new round=4 load=8.97 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23261846 cyc/tick=5184163 entity p50=0.421ms p95=0.641ms compute p50=0.362ms p95=0.578ms commit p50=0.061ms p95=0.080ms
game-base round=4 load=8.33 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22993343 cyc/tick=5262800 entity p50=0.420ms p95=0.646ms compute p50=0.362ms p95=0.583ms commit p50=0.063ms p95=0.081ms
game-base round=5 load=8.33 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27273169 cyc/tick=7307637 entity p50=0.457ms p95=0.516ms compute p50=0.329ms p95=0.364ms commit p50=0.131ms p95=0.158ms
game-new round=5 load=8.33 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27702827 cyc/tick=7616059 entity p50=0.469ms p95=0.523ms compute p50=0.340ms p95=0.376ms commit p50=0.129ms p95=0.156ms
game-base round=5 load=8.33 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55109893 cyc/tick=15295542 entity p50=1.257ms p95=1.345ms compute p50=0.586ms p95=0.641ms commit p50=0.667ms p95=0.733ms
game-new round=5 load=8.33 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55971667 cyc/tick=16132552 entity p50=1.285ms p95=1.371ms compute p50=0.628ms p95=0.686ms commit p50=0.653ms p95=0.716ms
game-base round=5 load=8.33 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23038493 cyc/tick=4984077 entity p50=0.414ms p95=0.629ms compute p50=0.357ms p95=0.567ms commit p50=0.062ms p95=0.079ms
game-new round=5 load=8.33 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23248321 cyc/tick=5166404 entity p50=0.418ms p95=0.642ms compute p50=0.360ms p95=0.583ms commit p50=0.061ms p95=0.080ms
game-new round=6 load=7.82 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27702652 cyc/tick=7748794 entity p50=0.480ms p95=0.522ms compute p50=0.346ms p95=0.379ms commit p50=0.133ms p95=0.154ms
game-base round=6 load=7.82 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27356197 cyc/tick=7589488 entity p50=0.456ms p95=0.506ms compute p50=0.345ms p95=0.380ms commit p50=0.117ms p95=0.139ms
game-new round=6 load=7.82 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55645066 cyc/tick=15789872 entity p50=1.257ms p95=1.393ms compute p50=0.612ms p95=0.696ms commit p50=0.643ms p95=0.717ms
game-base round=6 load=7.82 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55275041 cyc/tick=16097395 entity p50=1.298ms p95=1.383ms compute p50=0.627ms p95=0.677ms commit p50=0.667ms p95=0.726ms
game-new round=6 load=7.82 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23226094 cyc/tick=5263082 entity p50=0.419ms p95=0.637ms compute p50=0.362ms p95=0.573ms commit p50=0.061ms p95=0.080ms
game-base round=6 load=7.82 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22991518 cyc/tick=5059038 entity p50=0.413ms p95=0.636ms compute p50=0.355ms p95=0.573ms commit p50=0.062ms p95=0.080ms
```

二分（同一源码路径、缺省单元数，1 线程各一轮，只看指令 / 刻）：

```text
5adc54988（只有并行守卫）  tower 54177917 → 54725153  chase 22704214 → 22822110  pasture 26778171 → 27057288
66edc232f（守卫 + D2）     tower 54192400 → 55044127  chase 22703240 → 22851296  pasture 26775183 → 27037280
同路径编的 69979077a       见下一组 game-new（tower +1.05%、chase +0.97%、pasture +1.53%）
符号数（nm 行数）          起点 144355，5adc54988 146652（同一路径编）；本分支在工作树路径编的 154104
```

```text
game-base round=1 load=14.57 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=26876309 cyc/tick=5387049 entity p50=1.329ms p95=1.532ms compute p50=1.233ms p95=1.392ms commit p50=0.098ms p95=0.143ms
game-new round=1 load=14.57 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27197036 cyc/tick=5490181 entity p50=1.381ms p95=1.547ms compute p50=1.275ms p95=1.405ms commit p50=0.103ms p95=0.152ms
game-base round=1 load=13.73 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54251158 cyc/tick=11422554 entity p50=2.863ms p95=3.161ms compute p50=2.179ms p95=2.385ms commit p50=0.682ms p95=0.801ms
game-new round=1 load=13.73 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54794859 cyc/tick=11633721 entity p50=2.895ms p95=3.242ms compute p50=2.216ms p95=2.428ms commit p50=0.673ms p95=0.829ms
game-base round=1 load=12.79 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22703997 cyc/tick=4154179 entity p50=1.021ms p95=1.614ms compute p50=0.973ms p95=1.567ms commit p50=0.044ms p95=0.059ms
game-new round=1 load=12.79 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22929543 cyc/tick=4218187 entity p50=1.029ms p95=1.580ms compute p50=0.983ms p95=1.522ms commit p50=0.043ms p95=0.058ms
game-new round=2 load=12.79 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27280759 cyc/tick=5499608 entity p50=1.358ms p95=1.589ms compute p50=1.262ms p95=1.440ms commit p50=0.097ms p95=0.144ms
game-base round=2 load=11.92 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=26778423 cyc/tick=5310139 entity p50=1.320ms p95=1.460ms compute p50=1.222ms p95=1.336ms commit p50=0.095ms p95=0.127ms
game-new round=2 load=11.92 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54765666 cyc/tick=11404229 entity p50=2.863ms p95=3.142ms compute p50=2.191ms p95=2.387ms commit p50=0.670ms p95=0.775ms
game-base round=2 load=11.21 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54173838 cyc/tick=11905758 entity p50=2.995ms p95=3.297ms compute p50=2.319ms p95=2.534ms commit p50=0.673ms p95=0.773ms
game-new round=2 load=11.21 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22917626 cyc/tick=4198863 entity p50=1.010ms p95=1.535ms compute p50=0.966ms p95=1.499ms commit p50=0.042ms p95=0.054ms
game-base round=2 load=11.21 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22702511 cyc/tick=4153264 entity p50=1.004ms p95=1.536ms compute p50=0.959ms p95=1.491ms commit p50=0.044ms p95=0.057ms
```

### 38.3 两边都按单代码生成单元编

```text
game-base round=1 load=3.39 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27825536 cyc/tick=7199236 entity p50=1.670ms p95=6.009ms compute p50=1.498ms p95=5.234ms commit p50=0.164ms p95=0.719ms
game-new round=1 load=7.44 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27957734 cyc/tick=7060157 entity p50=1.620ms p95=5.769ms compute p50=1.460ms p95=5.072ms commit p50=0.156ms p95=0.654ms
game-base round=1 load=13.09 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55291777 cyc/tick=13183068 entity p50=3.275ms p95=7.512ms compute p50=2.483ms p95=5.988ms commit p50=0.796ms p95=1.502ms
game-new round=1 load=12.52 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55263400 cyc/tick=11951068 entity p50=3.011ms p95=3.365ms compute p50=2.300ms p95=2.556ms commit p50=0.707ms p95=0.831ms
game-base round=1 load=12.52 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23340157 cyc/tick=4373970 entity p50=1.055ms p95=1.627ms compute p50=1.006ms p95=1.577ms commit p50=0.045ms p95=0.068ms
game-new round=1 load=11.92 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23319993 cyc/tick=4318464 entity p50=1.050ms p95=1.587ms compute p50=1.003ms p95=1.545ms commit p50=0.045ms p95=0.063ms
game-new round=2 load=11.92 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27716022 cyc/tick=5490047 entity p50=1.370ms p95=1.486ms compute p50=1.269ms p95=1.370ms commit p50=0.100ms p95=0.124ms
game-base round=2 load=11.92 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27767325 cyc/tick=5458303 entity p50=1.367ms p95=1.470ms compute p50=1.263ms p95=1.348ms commit p50=0.102ms p95=0.127ms
game-new round=2 load=11.92 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55283147 cyc/tick=13790279 entity p50=3.313ms p95=11.629ms compute p50=2.499ms p95=9.260ms commit p50=0.815ms p95=2.252ms
game-base round=2 load=11.21 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55249642 cyc/tick=13216508 entity p50=3.239ms p95=9.483ms compute p50=2.452ms p95=7.326ms commit p50=0.785ms p95=1.923ms
game-new round=2 load=11.19 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23425526 cyc/tick=4725392 entity p50=1.172ms p95=3.500ms compute p50=1.124ms p95=3.256ms commit p50=0.052ms p95=0.180ms
game-base round=2 load=14.70 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23447865 cyc/tick=5121670 entity p50=1.275ms p95=4.280ms compute p50=1.219ms p95=3.989ms commit p50=0.058ms p95=0.259ms
game-base round=3 load=14.70 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27661019 cyc/tick=6463657 entity p50=1.573ms p95=5.320ms compute p50=1.433ms p95=4.831ms commit p50=0.138ms p95=0.568ms
game-new round=3 load=14.70 scene=pasture-500 threads=1 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27734925 cyc/tick=6069072 entity p50=1.574ms p95=1.863ms compute p50=1.422ms p95=1.657ms commit p50=0.145ms p95=0.208ms
game-base round=3 load=14.16 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55195990 cyc/tick=12352073 entity p50=3.169ms p95=3.430ms compute p50=2.408ms p95=2.622ms commit p50=0.756ms p95=0.843ms
game-new round=3 load=14.16 scene=tower-3x3 threads=1 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55219680 cyc/tick=12297856 entity p50=3.149ms p95=3.442ms compute p50=2.397ms p95=2.627ms commit p50=0.750ms p95=0.844ms
game-base round=3 load=13.35 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23311607 cyc/tick=4527821 entity p50=1.112ms p95=1.729ms compute p50=1.054ms p95=1.654ms commit p50=0.051ms p95=0.086ms
game-new round=3 load=13.35 scene=chase-obstacles threads=1 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23326499 cyc/tick=4538239 entity p50=1.135ms p95=1.726ms compute p50=1.071ms p95=1.666ms commit p50=0.051ms p95=0.088ms
game-base round=1 load=13.35 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28161024 cyc/tick=7879018 entity p50=0.516ms p95=0.647ms compute p50=0.374ms p95=0.484ms commit p50=0.142ms p95=0.178ms
game-new round=1 load=13.00 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28240136 cyc/tick=8459528 entity p50=0.520ms p95=0.668ms compute p50=0.388ms p95=0.486ms commit p50=0.131ms p95=0.180ms
game-base round=1 load=13.00 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56095023 cyc/tick=15676567 entity p50=1.303ms p95=1.412ms compute p50=0.606ms p95=0.659ms commit p50=0.695ms p95=0.775ms
game-new round=1 load=13.00 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56232192 cyc/tick=15788715 entity p50=1.299ms p95=1.396ms compute p50=0.615ms p95=0.661ms commit p50=0.682ms p95=0.755ms
game-base round=1 load=13.00 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23599738 cyc/tick=5427795 entity p50=0.431ms p95=0.663ms compute p50=0.371ms p95=0.600ms commit p50=0.061ms p95=0.084ms
game-new round=1 load=13.00 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23609526 cyc/tick=5420381 entity p50=0.435ms p95=0.651ms compute p50=0.374ms p95=0.595ms commit p50=0.062ms p95=0.081ms
game-new round=2 load=13.00 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28176020 cyc/tick=7664333 entity p50=0.478ms p95=0.534ms compute p50=0.348ms p95=0.387ms commit p50=0.128ms p95=0.154ms
game-base round=2 load=12.20 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28100745 cyc/tick=7455156 entity p50=0.468ms p95=0.520ms compute p50=0.340ms p95=0.374ms commit p50=0.128ms p95=0.158ms
game-new round=2 load=12.20 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56307004 cyc/tick=16093414 entity p50=1.305ms p95=1.413ms compute p50=0.629ms p95=0.687ms commit p50=0.674ms p95=0.749ms
game-base round=2 load=12.20 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56201767 cyc/tick=15802111 entity p50=1.302ms p95=1.393ms compute p50=0.616ms p95=0.663ms commit p50=0.687ms p95=0.756ms
game-new round=2 load=12.20 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23679826 cyc/tick=5558309 entity p50=0.435ms p95=0.666ms compute p50=0.373ms p95=0.604ms commit p50=0.061ms p95=0.081ms
game-base round=2 load=12.20 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23616999 cyc/tick=5458170 entity p50=0.439ms p95=0.662ms compute p50=0.376ms p95=0.599ms commit p50=0.062ms p95=0.085ms
game-base round=3 load=12.20 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28055561 cyc/tick=7369258 entity p50=0.467ms p95=0.516ms compute p50=0.337ms p95=0.371ms commit p50=0.130ms p95=0.155ms
game-new round=3 load=12.02 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28182481 cyc/tick=7663046 entity p50=0.484ms p95=0.540ms compute p50=0.353ms p95=0.386ms commit p50=0.132ms p95=0.161ms
game-base round=3 load=12.02 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56138905 cyc/tick=15661146 entity p50=1.298ms p95=1.393ms compute p50=0.610ms p95=0.655ms commit p50=0.689ms p95=0.765ms
game-new round=3 load=12.02 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56459568 cyc/tick=16683054 entity p50=1.354ms p95=1.468ms compute p50=0.655ms p95=0.711ms commit p50=0.698ms p95=0.777ms
game-base round=3 load=12.02 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23615115 cyc/tick=5540518 entity p50=0.445ms p95=0.690ms compute p50=0.382ms p95=0.623ms commit p50=0.065ms p95=0.086ms
game-new round=3 load=12.02 scene=chase-obstacles threads=7 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23595918 cyc/tick=5524532 entity p50=0.442ms p95=0.670ms compute p50=0.380ms p95=0.613ms commit p50=0.062ms p95=0.083ms
game-base round=1 load=10.19 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28152300 cyc/tick=7880652 entity p50=0.503ms p95=0.590ms compute p50=0.370ms p95=0.424ms commit p50=0.133ms p95=0.175ms
game-new round=1 load=10.19 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28240696 cyc/tick=8388797 entity p50=0.520ms p95=0.614ms compute p50=0.388ms p95=0.446ms commit p50=0.131ms p95=0.174ms
game-base round=1 load=10.19 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56318675 cyc/tick=16117664 entity p50=1.307ms p95=1.407ms compute p50=0.631ms p95=0.680ms commit p50=0.675ms p95=0.745ms
game-new round=1 load=10.19 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56110114 cyc/tick=20398416 entity p50=2.398ms p95=4.876ms compute p50=1.390ms p95=2.900ms commit p50=0.881ms p95=2.125ms
game-new round=2 load=13.06 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28239833 cyc/tick=10602765 entity p50=1.418ms p95=2.762ms compute p50=0.998ms p95=2.238ms commit p50=0.438ms p95=0.564ms
game-base round=2 load=13.06 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28113513 cyc/tick=8720137 entity p50=0.638ms p95=1.424ms compute p50=0.491ms p95=1.016ms commit p50=0.145ms p95=0.491ms
game-new round=2 load=13.06 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56178608 cyc/tick=15744748 entity p50=1.283ms p95=1.387ms compute p50=0.614ms p95=0.664ms commit p50=0.668ms p95=0.742ms
game-base round=2 load=13.05 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56166964 cyc/tick=15749843 entity p50=1.290ms p95=1.389ms compute p50=0.613ms p95=0.663ms commit p50=0.676ms p95=0.744ms
game-base round=3 load=13.05 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28108126 cyc/tick=7362004 entity p50=0.463ms p95=0.510ms compute p50=0.340ms p95=0.367ms commit p50=0.124ms p95=0.148ms
game-new round=3 load=13.05 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28143437 cyc/tick=7279917 entity p50=0.466ms p95=0.512ms compute p50=0.342ms p95=0.370ms commit p50=0.123ms p95=0.151ms
game-base round=3 load=13.05 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56113450 cyc/tick=15467755 entity p50=1.271ms p95=1.357ms compute p50=0.601ms p95=0.642ms commit p50=0.668ms p95=0.732ms
game-new round=3 load=12.65 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56334153 cyc/tick=16242925 entity p50=1.305ms p95=1.385ms compute p50=0.637ms p95=0.678ms commit p50=0.667ms p95=0.724ms
game-new round=4 load=12.65 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28140645 cyc/tick=7181401 entity p50=0.463ms p95=0.508ms compute p50=0.335ms p95=0.362ms commit p50=0.128ms p95=0.152ms
game-base round=4 load=12.65 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28156449 cyc/tick=7387344 entity p50=0.468ms p95=0.507ms compute p50=0.346ms p95=0.369ms commit p50=0.122ms p95=0.143ms
game-new round=4 load=12.65 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56266173 cyc/tick=15794437 entity p50=1.278ms p95=1.351ms compute p50=0.618ms p95=0.662ms commit p50=0.660ms p95=0.714ms
game-base round=4 load=12.04 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56010977 cyc/tick=20550902 entity p50=3.353ms p95=4.978ms compute p50=1.514ms p95=2.859ms commit p50=1.874ms p95=2.316ms
game-base round=5 load=12.04 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28222063 cyc/tick=9945285 entity p50=1.382ms p95=2.325ms compute p50=0.915ms p95=1.746ms commit p50=0.480ms p95=0.621ms
game-new round=5 load=15.24 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28192737 cyc/tick=9685782 entity p50=1.393ms p95=2.323ms compute p50=0.942ms p95=1.825ms commit p50=0.476ms p95=0.606ms
game-base round=5 load=15.24 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56206201 cyc/tick=17089631 entity p50=1.397ms p95=1.633ms compute p50=0.667ms p95=0.863ms commit p50=0.729ms p95=0.801ms
game-new round=5 load=14.82 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56256527 cyc/tick=16538863 entity p50=1.355ms p95=1.708ms compute p50=0.644ms p95=0.913ms commit p50=0.709ms p95=0.827ms
game-new round=6 load=14.82 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28223326 cyc/tick=8561718 entity p50=0.516ms p95=0.632ms compute p50=0.391ms p95=0.472ms commit p50=0.125ms p95=0.162ms
game-base round=6 load=14.82 scene=pasture-500 threads=7 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=28157211 cyc/tick=7338488 entity p50=0.462ms p95=0.526ms compute p50=0.340ms p95=0.377ms commit p50=0.122ms p95=0.153ms
game-new round=6 load=14.82 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56460660 cyc/tick=16817858 entity p50=1.344ms p95=1.447ms compute p50=0.665ms p95=0.709ms commit p50=0.671ms p95=0.766ms
game-base round=6 load=14.82 scene=tower-3x3 threads=7 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=56189235 cyc/tick=16739580 entity p50=1.369ms p95=1.653ms compute p50=0.649ms p95=0.822ms commit p50=0.719ms p95=0.848ms
game-base round=1 load=14.19 scene=pasture-500 threads=0 defaults=false mobs=500 alive=500 spread=18.6 digest=c7335581babe1d9a warm=200 ticks=1000 insn/tick=32622556 cyc/tick=7712106 entity p50=1.951ms p95=2.293ms compute p50=1.951ms p95=2.293ms commit p50=0.000ms p95=0.000ms
game-new round=1 load=14.19 scene=pasture-500 threads=0 defaults=false mobs=500 alive=500 spread=18.6 digest=c7335581babe1d9a warm=200 ticks=1000 insn/tick=32768225 cyc/tick=7739358 entity p50=1.941ms p95=2.321ms compute p50=1.941ms p95=2.321ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=13.45 scene=tower-3x3 threads=0 defaults=false mobs=350 alive=350 spread=7.2 digest=ffbacce518a6d250 warm=200 ticks=1000 insn/tick=665278011 cyc/tick=192325744 entity p50=49.300ms p95=54.587ms compute p50=49.300ms p95=54.587ms commit p50=0.000ms p95=0.000ms
game-new round=1 load=11.13 scene=tower-3x3 threads=0 defaults=false mobs=350 alive=350 spread=7.2 digest=ffbacce518a6d250 warm=200 ticks=1000 insn/tick=666492037 cyc/tick=189559120 entity p50=48.128ms p95=53.315ms compute p50=48.128ms p95=53.315ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=8.49 scene=chase-obstacles threads=0 defaults=false mobs=200 alive=200 spread=12.6 digest=e01af432979a08f1 warm=50 ticks=400 insn/tick=30144808 cyc/tick=6099562 entity p50=1.535ms p95=2.225ms compute p50=1.535ms p95=2.225ms commit p50=0.000ms p95=0.000ms
game-new round=1 load=8.49 scene=chase-obstacles threads=0 defaults=false mobs=200 alive=200 spread=12.6 digest=e01af432979a08f1 warm=50 ticks=400 insn/tick=30153823 cyc/tick=6079157 entity p50=1.518ms p95=2.203ms compute p50=1.518ms p95=2.203ms commit p50=0.000ms p95=0.000ms
```

### 38.4 精确驱动（缺省单元数，一轮）和其余 digest 组

```text
game-base round=1 load=12.01 scene=pasture-500 threads=0 defaults=false mobs=500 alive=500 spread=18.6 digest=c7335581babe1d9a warm=200 ticks=1000 insn/tick=32181090 cyc/tick=8884875 entity p50=2.201ms p95=6.100ms compute p50=2.201ms p95=6.100ms commit p50=0.000ms p95=0.000ms
game-new round=1 load=15.37 scene=pasture-500 threads=0 defaults=false mobs=500 alive=500 spread=18.6 digest=c7335581babe1d9a warm=200 ticks=1000 insn/tick=32074746 cyc/tick=8946474 entity p50=2.138ms p95=7.778ms compute p50=2.138ms p95=7.778ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=15.37 scene=tower-3x3 threads=0 defaults=false mobs=350 alive=350 spread=7.2 digest=ffbacce518a6d250 warm=200 ticks=1000 insn/tick=682516558 cyc/tick=181643697 entity p50=46.290ms p95=50.310ms compute p50=46.290ms p95=50.310ms commit p50=0.000ms p95=0.000ms
game-new round=1 load=9.52 scene=tower-3x3 threads=0 defaults=false mobs=350 alive=350 spread=7.2 digest=ffbacce518a6d250 warm=200 ticks=1000 insn/tick=689169148 cyc/tick=177837079 entity p50=45.034ms p95=49.102ms compute p50=45.034ms p95=49.102ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=6.52 scene=chase-obstacles threads=0 defaults=false mobs=200 alive=200 spread=12.6 digest=e01af432979a08f1 warm=50 ticks=400 insn/tick=29654618 cyc/tick=5959863 entity p50=1.478ms p95=2.158ms compute p50=1.478ms p95=2.158ms commit p50=0.000ms p95=0.000ms
game-new round=1 load=6.52 scene=chase-obstacles threads=0 defaults=false mobs=200 alive=200 spread=12.6 digest=e01af432979a08f1 warm=50 ticks=400 insn/tick=29682277 cyc/tick=5837697 entity p50=1.442ms p95=2.095ms compute p50=1.442ms p95=2.095ms commit p50=0.000ms p95=0.000ms
game-base round=1 load=5.48 scene=pasture-500 threads=7 defaults=true mobs=500 alive=500 spread=19.3 digest=f72e67637a3c2162 warm=200 ticks=1000 insn/tick=28047746 cyc/tick=7453883 entity p50=0.503ms p95=0.550ms compute p50=0.388ms p95=0.423ms commit p50=0.115ms p95=0.137ms
game-new round=1 load=6.00 scene=pasture-500 threads=7 defaults=true mobs=500 alive=500 spread=19.3 digest=f72e67637a3c2162 warm=200 ticks=1000 insn/tick=28313322 cyc/tick=7581823 entity p50=0.513ms p95=0.573ms compute p50=0.392ms p95=0.433ms commit p50=0.119ms p95=0.152ms
game-base round=1 load=6.00 scene=tower-3x3 threads=7 defaults=true mobs=350 alive=350 spread=7.1 digest=9fa19320b427effd warm=200 ticks=1000 insn/tick=28736087 cyc/tick=8186212 entity p50=0.576ms p95=0.615ms compute p50=0.395ms p95=0.420ms commit p50=0.179ms p95=0.207ms
game-new round=1 load=6.00 scene=tower-3x3 threads=7 defaults=true mobs=350 alive=350 spread=7.1 digest=9fa19320b427effd warm=200 ticks=1000 insn/tick=29045503 cyc/tick=8256657 entity p50=0.593ms p95=0.642ms compute p50=0.400ms p95=0.430ms commit p50=0.192ms p95=0.221ms
game-base round=1 load=6.00 scene=chase-obstacles threads=7 defaults=true mobs=200 alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 warm=50 ticks=400 insn/tick=19885035 cyc/tick=4855492 entity p50=0.421ms p95=0.654ms compute p50=0.355ms p95=0.601ms commit p50=0.059ms p95=0.080ms
game-new round=1 load=6.00 scene=chase-obstacles threads=7 defaults=true mobs=200 alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 warm=50 ticks=400 insn/tick=20060476 cyc/tick=5152694 entity p50=0.433ms p95=0.688ms compute p50=0.371ms p95=0.616ms commit p50=0.061ms p95=0.080ms
game-base round=1 load=6.00 scene=pasture-500 threads=2 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27077528 cyc/tick=6557360 entity p50=0.920ms p95=0.999ms compute p50=0.815ms p95=0.870ms commit p50=0.106ms p95=0.147ms
game-new round=1 load=6.00 scene=pasture-500 threads=2 defaults=false mobs=500 alive=500 spread=19.0 digest=639de80c9ba21ac4 warm=200 ticks=1000 insn/tick=27493451 cyc/tick=6730313 entity p50=0.934ms p95=1.066ms compute p50=0.827ms p95=0.913ms commit p50=0.106ms p95=0.162ms
game-base round=1 load=5.84 scene=tower-3x3 threads=2 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=54418025 cyc/tick=14005384 entity p50=2.150ms p95=2.803ms compute p50=1.493ms p95=2.106ms commit p50=0.654ms p95=0.736ms
game-new round=1 load=5.84 scene=tower-3x3 threads=2 defaults=false mobs=350 alive=350 spread=7.2 digest=bf7b94f64229a7f8 warm=200 ticks=1000 insn/tick=55027244 cyc/tick=14138911 entity p50=2.138ms p95=2.933ms compute p50=1.445ms p95=2.159ms commit p50=0.691ms p95=0.808ms
game-base round=1 load=5.77 scene=chase-obstacles threads=2 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=22833258 cyc/tick=5466487 entity p50=0.787ms p95=1.490ms compute p50=0.722ms p95=1.383ms commit p50=0.061ms p95=0.120ms
game-new round=1 load=5.77 scene=chase-obstacles threads=2 defaults=false mobs=200 alive=200 spread=12.7 digest=9f1d910600fb5cf8 warm=50 ticks=400 insn/tick=23039389 cyc/tick=6194494 entity p50=0.916ms p95=2.731ms compute p50=0.852ms p95=2.503ms commit p50=0.069ms p95=0.272ms
game-base round=1 load=5.77 scene=pasture-500 threads=2 defaults=true mobs=500 alive=500 spread=19.3 digest=f72e67637a3c2162 warm=200 ticks=1000 insn/tick=27729386 cyc/tick=6997680 entity p50=1.007ms p95=1.136ms compute p50=0.886ms p95=0.986ms commit p50=0.120ms p95=0.158ms
game-new round=1 load=5.77 scene=pasture-500 threads=2 defaults=true mobs=500 alive=500 spread=19.3 digest=f72e67637a3c2162 warm=200 ticks=1000 insn/tick=28110010 cyc/tick=8439547 entity p50=1.039ms p95=4.032ms compute p50=0.911ms p95=3.271ms commit p50=0.127ms p95=0.712ms
game-base round=1 load=6.19 scene=tower-3x3 threads=2 defaults=true mobs=350 alive=350 spread=7.1 digest=9fa19320b427effd warm=200 ticks=1000 insn/tick=28380926 cyc/tick=11128445 entity p50=2.985ms p95=5.158ms compute p50=2.427ms p95=4.502ms commit p50=0.549ms p95=0.773ms
game-new round=1 load=6.19 scene=tower-3x3 threads=2 defaults=true mobs=350 alive=350 spread=7.1 digest=9fa19320b427effd warm=200 ticks=1000 insn/tick=28703154 cyc/tick=7387978 entity p50=1.044ms p95=1.438ms compute p50=0.885ms p95=1.231ms commit p50=0.159ms p95=0.215ms
game-base round=1 load=6.26 scene=chase-obstacles threads=2 defaults=true mobs=200 alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 warm=50 ticks=400 insn/tick=19646683 cyc/tick=4217379 entity p50=0.668ms p95=1.006ms compute p50=0.620ms p95=0.957ms commit p50=0.046ms p95=0.061ms
game-new round=1 load=6.26 scene=chase-obstacles threads=2 defaults=true mobs=200 alive=200 spread=13.0 digest=2d0c4db0d0c1bed1 warm=50 ticks=400 insn/tick=19875170 cyc/tick=4377046 entity p50=0.684ms p95=1.077ms compute p50=0.640ms p95=1.008ms commit p50=0.048ms p95=0.076ms
```

### 38.5 高生灭（临时计数，量完已还原）

tower 场景开挤压伤害（上限 24），每刻往塔里放 2 头牛、在 (-10.5, -10.5) 附近扔 12 个圆石 / 泥土 / 木棍 / 小麦种子，
`BENCH_WARMUP=100 BENCH_TICKS=300`。计数：实体阶段（`ticking` 期间）生成的行、`with_mut` 里当场离表的行、
借出去的行离场、`end_tick` 时表里 `removed` 的行、并行驱动遇到已移除的行。

```text
CHURN threads=0 alive=534 spawn_mid_tick/t=3.41 depart_in_place/t=8.77 depart_taken/t=0.00 removed_at_end/t=0.00 parallel_guard/t=0.00
DRIVER-READ scene=tower-3x3 threads=0 defaults=false mobs=350 alive=534 spread=11.0 digest=b2ec4e86548f281f warm=100 ticks=300 insn/tick=79954608 cyc/tick=20285831 entity p50=5.117ms p95=5.509ms compute p50=5.117ms p95=5.509ms commit p50=0.000ms p95=0.000ms
CHURN threads=7 alive=514 spawn_mid_tick/t=3.36 depart_in_place/t=7.81 depart_taken/t=0.00 removed_at_end/t=0.00 parallel_guard/t=0.00
DRIVER-READ scene=tower-3x3 threads=7 defaults=false mobs=350 alive=514 spread=11.4 digest=77bc96e8da2b871e warm=100 ticks=300 insn/tick=24028613 cyc/tick=7488101 entity p50=0.715ms p95=0.912ms compute p50=0.253ms p95=0.277ms commit p50=0.458ms p95=0.654ms
```

### 38.6 验收原文

debug 一串（提交 `2ce48d70d` 上跑；之后改了爆炸伤经验球、物品挨爆炸发事件和对拍夹具）：

```
[fmt] exit 0
[clippy] exit 0 warnings=0
[test] exit 0                       workspace: 6307 passed 0 failed 71 ignored
[loaded] exit 0                     BAMBOO_TEST_LOADED=1 mc-bamboo-game: 2385 passed 0 failed 40 ignored
[probe 36800] exit 0 PROBE RESULT 1028/1028 checks passed
[probe 36810] exit 0 PROBE RESULT 1028/1028 checks passed   (PROBE_ISLANDS=default PROBE_ISLAND_THREADS=default)
```

最终代码（`31d6cc853`）上重跑：

```
[fmt] exit 0
[clippy] exit 0 warnings=0
[test blocks] exit 0 1679 passed 0 failed
ENTITY ORACLE: 165 cases, 3593 steps, 0 mismatches
total: 10449 cases, 10277 pass, 0 fail, 0 blocked (0 of unported classes, 0 by unported neighbours), 172 excluded
MACHINE RESULT: 0 mismatches
loot oracle: 5561 compared (4007 block, 777 chest, 777 entity, 0 function), 46 excluded, 0 skipped, 0 mismatched
MENU RESULT: 0 mismatches
entity-data: 161 official types, 159 compared, 108 pairing items, 1931 reset values (0 on slots with a random official initial value), 623 slots without a reset, 0 mismatches
[cache_diff 4000] 合计：0 刻不一致（应为 0）
[cache_diff 4000 immediate] 合计：0 刻不一致（应为 0）
[test game] exit 0 2385 passed 0 failed
[probe 36800] exit 0 PROBE RESULT 1028/1028 checks passed
[probe 36810] exit 0 PROBE RESULT 1028/1028 checks passed
```

`mob-oracle java --show 2000`：

```
起点 2d422b840                                   mob oracle: 237 mismatches
改完、夹具未动                                     mob oracle: 383 mismatches
egg_hit_cow / 附着弹射物夹具当场入名单             mob oracle: 381 mismatches
下界、村民夹具当场入名单，铜傀儡建造题只 tick 原傀儡  mob oracle: 321 mismatches
爆炸伤经验球、下界题补报同刻生灭                    mob oracle: 240 mismatches
物品挨爆炸发 ENTITY_DAMAGE                          mob oracle: 238 mismatches
```

和起点逐组比，只多 `attached_projectile_wither_skull_frame_pop` 1 条：官方事件顺序
`projectile_land, entity_die, block_change, entity_damage`，Bamboo `projectile_land, entity_damage, entity_die,
block_change`（爆炸按种类分遍，物品在悬挂物之前）。

## 39. 游戏事件监听表只登记真正的监听者的测量（2026-12-07，分支 `game-event-listener-registry`）

结论和表格见 `performance-optimizations.md` 第 62 节。机器 Apple M4 Pro（14 核），这段时间机器上同时有别的任务在编译和
跑测试，1 分钟负载 17–27；指令数受负载影响小，耗时只看同一轮里改前改后的相对关系。

### 39.1 二进制和命令

- 改前：起点 `c4ff5ebec` 加上基准两个提交（`db8de331a`、`d79686dae`），release 编出的 `mc-bamboo-game` 测试二进制
  拷成 `bench-base`；改后：`e735b38ec` 编出的拷成 `bench-new`。`oracle-samples` 特性下另编一份 `-count`，只用来
  数每刻事件数（这个特性会加记账，不用它量耗时）。
- 红石缓存基准 `cache_bench` 和差分 `cache_diff` 是 `tools/mc-bamboo-hit-rate` 的两个二进制，`cargo build --release
  -p mc-bamboo-hit-rate` 在起点和改后各编一次，拷成 `cache_bench-base` / `cache_bench-new`、`cache_diff-base` /
  `cache_diff-new`。

```sh
# 本节基准（每个场景 5 轮，同一轮里改前、改后各跑一次）
BENCH_STORAGE=512 BENCH_SENSORS=0 bench-$which game_event_bench --ignored --nocapture --test-threads 1
BENCH_STORAGE=512 BENCH_SENSORS=4 ...
BENCH_STORAGE=64  BENCH_SENSORS=0 ...
BENCH_STORAGE=0   BENCH_SENSORS=0 ...
BENCH_STORAGE=0   BENCH_SENSORS=4 ...
# 每刻事件数（oracle-samples 特性，各跑一次）
BENCH_STORAGE=512 BENCH_SENSORS=0 bench-$which-count game_event_bench --ignored --nocapture --test-threads 1
# 红石缓存（5 轮，奇数轮先改前、偶数轮先改后）
cache_bench-$which 4000 1
cache_diff-$which 4000
cache_diff-$which 4000 immediate
# 实体驱动（实体线程 1 和 7，各 3 轮交替）
BENCH_SCENE=pasture BENCH_WARMUP=200 BENCH_TICKS=1000 BENCH_ENTITY_THREADS=$threads bench-$which entity_driver_scenes --ignored --nocapture --test-threads 1
BENCH_SCENE=tower   BENCH_WARMUP=200 BENCH_TICKS=1000 ...
BENCH_SCENE=chase   BENCH_WARMUP=50  BENCH_TICKS=400  ...
```

`GE-BENCH` 的 `registered` 是计量结束时表里登记的方块实体个数，`table_in_use` 是 600 个计量刻里表不为空的刻数。
`GE-EMIT` 是在第一个活塞处用 `World::game_event` 连发 20000 次 `BLOCK_ACTIVATE` 的单价。

### 39.2 游戏事件基准原始输出

```text
ge-base round=1 GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=512 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26733691 cyc/tick=5239996 tick p50=0.696ms p95=2.972ms mean=1.349ms
ge-base round=1 GE-EMIT storage=512 sensors=0 emits=20000 insn/event=1392723 cyc/event=250268 ns/event=63845.8
ge-new round=1 GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10768879 cyc/tick=2402366 tick p50=0.605ms p95=0.763ms mean=0.610ms
ge-new round=1 GE-EMIT storage=512 sensors=0 emits=20000 insn/event=171 cyc/event=40 ns/event=11.0
ge-base round=2 GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=512 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26727570 cyc/tick=5082645 tick p50=0.621ms p95=2.686ms mean=1.257ms
ge-base round=2 GE-EMIT storage=512 sensors=0 emits=20000 insn/event=1392750 cyc/event=231356 ns/event=57191.5
ge-new round=2 GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10767036 cyc/tick=2324922 tick p50=0.567ms p95=0.675ms mean=0.572ms
ge-new round=2 GE-EMIT storage=512 sensors=0 emits=20000 insn/event=171 cyc/event=42 ns/event=10.4
ge-base round=3 GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=512 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26776374 cyc/tick=5099747 tick p50=0.629ms p95=2.710ms mean=1.261ms
ge-base round=3 GE-EMIT storage=512 sensors=0 emits=20000 insn/event=1392724 cyc/event=231046 ns/event=57131.9
ge-new round=3 GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10770933 cyc/tick=2299301 tick p50=0.563ms p95=0.677ms mean=0.567ms
ge-new round=3 GE-EMIT storage=512 sensors=0 emits=20000 insn/event=171 cyc/event=42 ns/event=10.4
ge-base round=4 GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=512 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26724814 cyc/tick=5015393 tick p50=0.615ms p95=2.637ms mean=1.237ms
ge-base round=4 GE-EMIT storage=512 sensors=0 emits=20000 insn/event=1392611 cyc/event=234899 ns/event=57944.2
ge-new round=4 GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10775469 cyc/tick=2282338 tick p50=0.555ms p95=0.665ms mean=0.564ms
ge-new round=4 GE-EMIT storage=512 sensors=0 emits=20000 insn/event=171 cyc/event=41 ns/event=10.8
ge-base round=5 GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=512 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26721992 cyc/tick=5012731 tick p50=0.616ms p95=2.652ms mean=1.241ms
ge-base round=5 GE-EMIT storage=512 sensors=0 emits=20000 insn/event=1392638 cyc/event=232150 ns/event=57480.5
ge-new round=5 GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10765030 cyc/tick=2327112 tick p50=0.569ms p95=0.689ms mean=0.578ms
ge-new round=5 GE-EMIT storage=512 sensors=0 emits=20000 insn/event=171 cyc/event=41 ns/event=10.3
ge-base round=1 GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=516 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26823100 cyc/tick=5225727 tick p50=0.624ms p95=2.953ms mean=1.291ms
ge-base round=1 GE-EMIT storage=512 sensors=4 emits=20000 insn/event=1399775 cyc/event=250102 ns/event=61958.7
ge-new round=1 GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10929802 cyc/tick=2309178 tick p50=0.563ms p95=0.685ms mean=0.568ms
ge-new round=1 GE-EMIT storage=512 sensors=4 emits=20000 insn/event=11449 cyc/event=1870 ns/event=466.3
ge-base round=2 GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=516 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26823727 cyc/tick=5102078 tick p50=0.634ms p95=2.719ms mean=1.263ms
ge-base round=2 GE-EMIT storage=512 sensors=4 emits=20000 insn/event=1399619 cyc/event=240265 ns/event=59108.5
ge-new round=2 GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10926706 cyc/tick=2319897 tick p50=0.564ms p95=0.688ms mean=0.570ms
ge-new round=2 GE-EMIT storage=512 sensors=4 emits=20000 insn/event=11424 cyc/event=1832 ns/event=455.6
ge-base round=3 GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=516 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26819558 cyc/tick=5024864 tick p50=0.613ms p95=2.623ms mean=1.235ms
ge-base round=3 GE-EMIT storage=512 sensors=4 emits=20000 insn/event=1399666 cyc/event=240869 ns/event=59097.7
ge-new round=3 GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10930612 cyc/tick=2315791 tick p50=0.559ms p95=0.689ms mean=0.567ms
ge-new round=3 GE-EMIT storage=512 sensors=4 emits=20000 insn/event=11424 cyc/event=1910 ns/event=477.9
ge-base round=4 GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=516 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26825165 cyc/tick=5199337 tick p50=0.636ms p95=2.908ms mean=1.286ms
ge-base round=4 GE-EMIT storage=512 sensors=4 emits=20000 insn/event=1399620 cyc/event=233208 ns/event=57346.9
ge-new round=4 GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10925669 cyc/tick=2311179 tick p50=0.561ms p95=0.687ms mean=0.567ms
ge-new round=4 GE-EMIT storage=512 sensors=4 emits=20000 insn/event=11420 cyc/event=1907 ns/event=481.1
ge-base round=5 GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=516 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26823442 cyc/tick=5080583 tick p50=0.620ms p95=2.697ms mean=1.249ms
ge-base round=5 GE-EMIT storage=512 sensors=4 emits=20000 insn/event=1399799 cyc/event=237743 ns/event=58019.0
ge-new round=5 GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10928675 cyc/tick=2334300 tick p50=0.574ms p95=0.708ms mean=0.576ms
ge-new round=5 GE-EMIT storage=512 sensors=4 emits=20000 insn/event=11470 cyc/event=1827 ns/event=455.3
ge-base round=1 GE-BENCH storage=64 pistons=32 cows=100 sensors=0 block_entities=64 registered=64 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=11639549 cyc/tick=2500010 tick p50=0.577ms p95=0.835ms mean=0.617ms
ge-base round=1 GE-EMIT storage=64 sensors=0 emits=20000 insn/event=61948 cyc/event=9772 ns/event=2521.8
ge-new round=1 GE-BENCH storage=64 pistons=32 cows=100 sensors=0 block_entities=64 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10615548 cyc/tick=2245661 tick p50=0.548ms p95=0.658ms mean=0.550ms
ge-new round=1 GE-EMIT storage=64 sensors=0 emits=20000 insn/event=171 cyc/event=41 ns/event=10.2
ge-base round=2 GE-BENCH storage=64 pistons=32 cows=100 sensors=0 block_entities=64 registered=64 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=11642450 cyc/tick=2493459 tick p50=0.564ms p95=0.813ms mean=0.610ms
ge-base round=2 GE-EMIT storage=64 sensors=0 emits=20000 insn/event=62013 cyc/event=10047 ns/event=2517.1
ge-new round=2 GE-BENCH storage=64 pistons=32 cows=100 sensors=0 block_entities=64 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10610440 cyc/tick=2255115 tick p50=0.556ms p95=0.671ms mean=0.558ms
ge-new round=2 GE-EMIT storage=64 sensors=0 emits=20000 insn/event=171 cyc/event=41 ns/event=10.6
ge-base round=3 GE-BENCH storage=64 pistons=32 cows=100 sensors=0 block_entities=64 registered=64 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=11638077 cyc/tick=2462221 tick p50=0.568ms p95=0.818ms mean=0.609ms
ge-base round=3 GE-EMIT storage=64 sensors=0 emits=20000 insn/event=62024 cyc/event=10296 ns/event=2592.4
ge-new round=3 GE-BENCH storage=64 pistons=32 cows=100 sensors=0 block_entities=64 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10611747 cyc/tick=2254110 tick p50=0.559ms p95=0.671ms mean=0.561ms
ge-new round=3 GE-EMIT storage=64 sensors=0 emits=20000 insn/event=171 cyc/event=42 ns/event=10.6
ge-base round=4 GE-BENCH storage=64 pistons=32 cows=100 sensors=0 block_entities=64 registered=64 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=11650014 cyc/tick=2503466 tick p50=0.569ms p95=0.817ms mean=0.621ms
ge-base round=4 GE-EMIT storage=64 sensors=0 emits=20000 insn/event=62049 cyc/event=10337 ns/event=2575.6
ge-new round=4 GE-BENCH storage=64 pistons=32 cows=100 sensors=0 block_entities=64 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10615614 cyc/tick=2272150 tick p50=0.553ms p95=0.679ms mean=0.558ms
ge-new round=4 GE-EMIT storage=64 sensors=0 emits=20000 insn/event=171 cyc/event=42 ns/event=10.6
ge-base round=5 GE-BENCH storage=64 pistons=32 cows=100 sensors=0 block_entities=64 registered=64 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=11646471 cyc/tick=2507368 tick p50=0.570ms p95=0.810ms mean=0.615ms
ge-base round=5 GE-EMIT storage=64 sensors=0 emits=20000 insn/event=61956 cyc/event=10150 ns/event=2532.1
ge-new round=5 GE-BENCH storage=64 pistons=32 cows=100 sensors=0 block_entities=64 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10618223 cyc/tick=2253886 tick p50=0.548ms p95=0.657ms mean=0.553ms
ge-new round=5 GE-EMIT storage=64 sensors=0 emits=20000 insn/event=171 cyc/event=42 ns/event=11.1
ge-base round=1 GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=400/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10666069 cyc/tick=2235391 tick p50=0.537ms p95=0.676ms mean=0.550ms
ge-base round=1 GE-EMIT storage=0 sensors=0 emits=20000 insn/event=170 cyc/event=40 ns/event=9.9
ge-new round=1 GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10263395 cyc/tick=2165299 tick p50=0.528ms p95=0.634ms mean=0.533ms
ge-new round=1 GE-EMIT storage=0 sensors=0 emits=20000 insn/event=171 cyc/event=40 ns/event=10.1
ge-base round=2 GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=400/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10678578 cyc/tick=2282888 tick p50=0.561ms p95=0.711ms mean=0.566ms
ge-base round=2 GE-EMIT storage=0 sensors=0 emits=20000 insn/event=170 cyc/event=40 ns/event=9.6
ge-new round=2 GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10273066 cyc/tick=2171890 tick p50=0.528ms p95=0.634ms mean=0.534ms
ge-new round=2 GE-EMIT storage=0 sensors=0 emits=20000 insn/event=171 cyc/event=41 ns/event=10.3
ge-base round=3 GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=400/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10671150 cyc/tick=2262122 tick p50=0.544ms p95=0.689ms mean=0.558ms
ge-base round=3 GE-EMIT storage=0 sensors=0 emits=20000 insn/event=170 cyc/event=41 ns/event=10.2
ge-new round=3 GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10284873 cyc/tick=2174718 tick p50=0.532ms p95=0.647ms mean=0.537ms
ge-new round=3 GE-EMIT storage=0 sensors=0 emits=20000 insn/event=171 cyc/event=41 ns/event=10.3
ge-base round=4 GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=400/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10669747 cyc/tick=2246769 tick p50=0.535ms p95=0.674ms mean=0.554ms
ge-base round=4 GE-EMIT storage=0 sensors=0 emits=20000 insn/event=170 cyc/event=41 ns/event=10.2
ge-new round=4 GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10261180 cyc/tick=2173050 tick p50=0.530ms p95=0.634ms mean=0.533ms
ge-new round=4 GE-EMIT storage=0 sensors=0 emits=20000 insn/event=171 cyc/event=41 ns/event=10.3
ge-base round=5 GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=400/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10668328 cyc/tick=2278206 tick p50=0.545ms p95=0.689ms mean=0.562ms
ge-base round=5 GE-EMIT storage=0 sensors=0 emits=20000 insn/event=170 cyc/event=40 ns/event=10.2
ge-new round=5 GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10259366 cyc/tick=2158892 tick p50=0.525ms p95=0.633ms mean=0.530ms
ge-new round=5 GE-EMIT storage=0 sensors=0 emits=20000 insn/event=171 cyc/event=41 ns/event=10.0
ge-base-count GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=512 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26697765 cyc/tick=5597553 tick p50=0.632ms p95=3.044ms mean=1.373ms
ge-base-count GE-EMIT storage=512 sensors=0 emits=20000 insn/event=1392851 cyc/event=282202 ns/event=68419.1
ge-base-count GE-COUNT storage=512 pistons=32 cows=100 sensors=0 ticks=120 events=1484 events/tick=12.37
ge-new-count GE-BENCH storage=512 pistons=32 cows=100 sensors=0 block_entities=512 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10777959 cyc/tick=2295311 tick p50=0.561ms p95=0.673ms mean=0.566ms
ge-new-count GE-EMIT storage=512 sensors=0 emits=20000 insn/event=202 cyc/event=50 ns/event=12.8
ge-new-count GE-COUNT storage=512 pistons=32 cows=100 sensors=0 ticks=120 events=1484 events/tick=12.37
ge-base-count GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=516 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=26819705 cyc/tick=5959912 tick p50=0.678ms p95=3.445ms mean=1.488ms
ge-base-count GE-EMIT storage=512 sensors=4 emits=20000 insn/event=1399664 cyc/event=293323 ns/event=71669.6
ge-base-count GE-COUNT storage=512 pistons=32 cows=100 sensors=4 ticks=120 events=1496 events/tick=12.47
ge-new-count GE-BENCH storage=512 pistons=32 cows=100 sensors=4 block_entities=516 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10937526 cyc/tick=2318597 tick p50=0.562ms p95=0.689ms mean=0.571ms
ge-new-count GE-EMIT storage=512 sensors=4 emits=20000 insn/event=11438 cyc/event=1893 ns/event=474.1
ge-new-count GE-COUNT storage=512 pistons=32 cows=100 sensors=4 ticks=120 events=1496 events/tick=12.47
ge-base-count GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=400/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10649094 cyc/tick=2235160 tick p50=0.533ms p95=0.676ms mean=0.549ms
ge-base-count GE-EMIT storage=0 sensors=0 emits=20000 insn/event=200 cyc/event=48 ns/event=11.9
ge-base-count GE-COUNT storage=0 pistons=32 cows=100 sensors=0 ticks=120 events=1482 events/tick=12.35
ge-new-count GE-BENCH storage=0 pistons=32 cows=100 sensors=0 block_entities=0 registered=0 table_in_use=0/600 digest=4b23b4d618c6622a warm=120 ticks=600 insn/tick=10285462 cyc/tick=2215233 tick p50=0.539ms p95=0.652ms mean=0.549ms
ge-new-count GE-EMIT storage=0 sensors=0 emits=20000 insn/event=201 cyc/event=50 ns/event=12.3
ge-new-count GE-COUNT storage=0 pistons=32 cows=100 sensors=0 ticks=120 events=1482 events/tick=12.35
ge-base round=1 GE-BENCH storage=0 sensors=4 block_entities=4 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a insn/tick=10777159 cyc/tick=2438888 tick p50=0.587ms p95=0.788ms mean=0.608ms
ge-base round=1 GE-EMIT storage=0 sensors=4 emits=20000 insn/event=13817 cyc/event=2257 ns/event=581.5
ge-new round=1 GE-BENCH storage=0 sensors=4 block_entities=4 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a insn/tick=10427319 cyc/tick=2302405 tick p50=0.559ms p95=0.717ms mean=0.575ms
ge-new round=1 GE-EMIT storage=0 sensors=4 emits=20000 insn/event=11465 cyc/event=1874 ns/event=472.9
ge-base round=2 GE-BENCH storage=0 sensors=4 block_entities=4 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a insn/tick=10759173 cyc/tick=2274848 tick p50=0.539ms p95=0.691ms mean=0.566ms
ge-base round=2 GE-EMIT storage=0 sensors=4 emits=20000 insn/event=13818 cyc/event=2233 ns/event=549.1
ge-new round=2 GE-BENCH storage=0 sensors=4 block_entities=4 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a insn/tick=10419272 cyc/tick=2184731 tick p50=0.555ms p95=0.680ms mean=0.562ms
ge-new round=2 GE-EMIT storage=0 sensors=4 emits=20000 insn/event=11429 cyc/event=1841 ns/event=475.3
ge-base round=3 GE-BENCH storage=0 sensors=4 block_entities=4 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a insn/tick=10766805 cyc/tick=2330770 tick p50=0.570ms p95=0.750ms mean=0.593ms
ge-base round=3 GE-EMIT storage=0 sensors=4 emits=20000 insn/event=13953 cyc/event=2300 ns/event=562.3
ge-new round=3 GE-BENCH storage=0 sensors=4 block_entities=4 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a insn/tick=10420992 cyc/tick=2196222 tick p50=0.539ms p95=0.667ms mean=0.546ms
ge-new round=3 GE-EMIT storage=0 sensors=4 emits=20000 insn/event=11426 cyc/event=1866 ns/event=467.2
ge-base round=4 GE-BENCH storage=0 sensors=4 block_entities=4 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a insn/tick=10770077 cyc/tick=2267005 tick p50=0.543ms p95=0.705ms mean=0.564ms
ge-base round=4 GE-EMIT storage=0 sensors=4 emits=20000 insn/event=13819 cyc/event=2258 ns/event=573.5
ge-new round=4 GE-BENCH storage=0 sensors=4 block_entities=4 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a insn/tick=10418939 cyc/tick=2259842 tick p50=0.560ms p95=0.707ms mean=0.565ms
ge-new round=4 GE-EMIT storage=0 sensors=4 emits=20000 insn/event=11424 cyc/event=1826 ns/event=470.6
ge-base round=5 GE-BENCH storage=0 sensors=4 block_entities=4 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a insn/tick=10780058 cyc/tick=2400254 tick p50=0.584ms p95=0.761ms mean=0.601ms
ge-base round=5 GE-EMIT storage=0 sensors=4 emits=20000 insn/event=13817 cyc/event=2209 ns/event=576.1
ge-new round=5 GE-BENCH storage=0 sensors=4 block_entities=4 registered=4 table_in_use=600/600 digest=4b23b4d618c6622a insn/tick=10455952 cyc/tick=2315598 tick p50=0.555ms p95=0.708ms mean=0.571ms
ge-new round=5 GE-EMIT storage=0 sensors=4 emits=20000 insn/event=11427 cyc/event=1840 ns/event=457.6
```

`registered` / `table_in_use` 的变化就是这次的改动：改前漏斗熔炉全在表里、表一直不空（只有活塞时改前移动中的活塞让
600 刻里 400 刻表不空），改后只剩感测体。digest（牛和活塞的世界状态）改前改后逐个相同，`GE-COUNT` 的事件数也相同。

### 39.3 红石缓存基准和实体驱动原始输出

```text
cache_bench round=1 build=base load=27.27
  中继器时钟: 关 13.927 ms / 开 13.790 ms / 1.01× (3481.7 → 3447.6 ns/tick) 触发 30 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  侦测器时钟: 关 1.932 ms / 开 1.951 ms / 0.99× (483.1 → 487.8 ns/tick) 触发 32 / 直达 31 / 命中 0 / 记录 0 / 停录点 3
  活塞门: 关 12.108 ms / 开 10.914 ms / 1.11× (3026.9 → 2728.5 ns/tick) 触发 13 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  红石线阵列: 关 1285.079 ms / 开 33.321 ms / 38.57× (321269.8 → 8330.3 ns/tick) 触发 333 / 直达 0 / 命中 330 / 记录 2 / 停录点 0
  漏斗链: 关 18.883 ms / 开 19.315 ms / 0.98× (4720.7 → 4828.7 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  物品分类机: 关 27.824 ms / 开 29.448 ms / 0.94× (6955.9 → 7362.0 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  比较器阵列: 关 15.152 ms / 开 15.234 ms / 0.99× (3787.9 → 3808.6 ns/tick) 触发 49 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  互质时钟汇合: 关 91.769 ms / 开 92.242 ms / 0.99× (22942.3 → 23060.5 ns/tick) 触发 76 / 直达 7 / 命中 0 / 记录 0 / 停录点 3
  熔炉阵列: 关 42.530 ms / 开 43.941 ms / 0.97× (10632.4 → 10985.2 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
cache_bench round=1 build=new load=25.65
  中继器时钟: 关 13.733 ms / 开 13.935 ms / 0.99× (3433.3 → 3483.7 ns/tick) 触发 30 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  侦测器时钟: 关 1.858 ms / 开 1.912 ms / 0.97× (464.4 → 477.9 ns/tick) 触发 32 / 直达 31 / 命中 0 / 记录 0 / 停录点 3
  活塞门: 关 11.419 ms / 开 11.320 ms / 1.01× (2854.7 → 2830.1 ns/tick) 触发 13 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  红石线阵列: 关 1290.280 ms / 开 32.591 ms / 39.59× (322570.0 → 8147.6 ns/tick) 触发 333 / 直达 0 / 命中 330 / 记录 2 / 停录点 0
  漏斗链: 关 18.970 ms / 开 18.962 ms / 1.00× (4742.6 → 4740.6 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  物品分类机: 关 26.578 ms / 开 27.640 ms / 0.96× (6644.6 → 6910.0 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  比较器阵列: 关 15.027 ms / 开 15.039 ms / 1.00× (3756.8 → 3759.7 ns/tick) 触发 49 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  互质时钟汇合: 关 92.540 ms / 开 92.155 ms / 1.00× (23135.1 → 23038.6 ns/tick) 触发 76 / 直达 7 / 命中 0 / 记录 0 / 停录点 3
  熔炉阵列: 关 41.257 ms / 开 41.864 ms / 0.99× (10314.3 → 10466.1 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
cache_bench round=2 build=new load=25.65
  中继器时钟: 关 13.400 ms / 开 13.503 ms / 0.99× (3350.0 → 3375.6 ns/tick) 触发 30 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  侦测器时钟: 关 1.866 ms / 开 1.871 ms / 1.00× (466.5 → 467.7 ns/tick) 触发 32 / 直达 31 / 命中 0 / 记录 0 / 停录点 3
  活塞门: 关 11.408 ms / 开 11.382 ms / 1.00× (2851.9 → 2845.5 ns/tick) 触发 13 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  红石线阵列: 关 1279.003 ms / 开 32.921 ms / 38.85× (319750.7 → 8230.2 ns/tick) 触发 333 / 直达 0 / 命中 330 / 记录 2 / 停录点 0
  漏斗链: 关 18.744 ms / 开 19.018 ms / 0.99× (4686.0 → 4754.6 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  物品分类机: 关 26.633 ms / 开 27.509 ms / 0.97× (6658.2 → 6877.1 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  比较器阵列: 关 14.928 ms / 开 15.016 ms / 0.99× (3732.1 → 3754.1 ns/tick) 触发 49 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  互质时钟汇合: 关 91.440 ms / 开 91.624 ms / 1.00× (22859.9 → 22905.9 ns/tick) 触发 76 / 直达 7 / 命中 0 / 记录 0 / 停录点 3
  熔炉阵列: 关 41.491 ms / 开 42.566 ms / 0.97× (10372.8 → 10641.5 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
cache_bench round=2 build=base load=24.55
  中继器时钟: 关 13.739 ms / 开 13.634 ms / 1.01× (3434.8 → 3408.4 ns/tick) 触发 30 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  侦测器时钟: 关 1.920 ms / 开 1.881 ms / 1.02× (480.0 → 470.1 ns/tick) 触发 32 / 直达 31 / 命中 0 / 记录 0 / 停录点 3
  活塞门: 关 11.294 ms / 开 11.424 ms / 0.99× (2823.4 → 2856.1 ns/tick) 触发 13 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  红石线阵列: 关 1285.812 ms / 开 32.368 ms / 39.73× (321453.0 → 8091.9 ns/tick) 触发 333 / 直达 0 / 命中 330 / 记录 2 / 停录点 0
  漏斗链: 关 18.036 ms / 开 18.668 ms / 0.97× (4509.1 → 4667.1 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  物品分类机: 关 26.279 ms / 开 27.375 ms / 0.96× (6569.8 → 6843.6 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  比较器阵列: 关 14.789 ms / 开 14.701 ms / 1.01× (3697.2 → 3675.2 ns/tick) 触发 49 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  互质时钟汇合: 关 92.315 ms / 开 92.360 ms / 1.00× (23078.8 → 23090.1 ns/tick) 触发 76 / 直达 7 / 命中 0 / 记录 0 / 停录点 3
  熔炉阵列: 关 42.109 ms / 开 43.264 ms / 0.97× (10527.4 → 10815.9 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
cache_bench round=3 build=base load=24.55
  中继器时钟: 关 13.793 ms / 开 13.550 ms / 1.02× (3448.2 → 3387.6 ns/tick) 触发 30 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  侦测器时钟: 关 1.858 ms / 开 1.871 ms / 0.99× (464.4 → 467.7 ns/tick) 触发 32 / 直达 31 / 命中 0 / 记录 0 / 停录点 3
  活塞门: 关 11.267 ms / 开 11.029 ms / 1.02× (2816.6 → 2757.2 ns/tick) 触发 13 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  红石线阵列: 关 1277.808 ms / 开 33.123 ms / 38.58× (319452.1 → 8280.8 ns/tick) 触发 333 / 直达 0 / 命中 330 / 记录 2 / 停录点 0
  漏斗链: 关 18.396 ms / 开 18.673 ms / 0.99× (4599.1 → 4668.2 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  物品分类机: 关 26.652 ms / 开 27.270 ms / 0.98× (6662.9 → 6817.6 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  比较器阵列: 关 15.186 ms / 开 14.925 ms / 1.02× (3796.4 → 3731.2 ns/tick) 触发 49 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  互质时钟汇合: 关 94.573 ms / 开 92.756 ms / 1.02× (23643.4 → 23188.9 ns/tick) 触发 76 / 直达 7 / 命中 0 / 记录 0 / 停录点 3
  熔炉阵列: 关 42.316 ms / 开 42.495 ms / 1.00× (10578.9 → 10623.8 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
cache_bench round=3 build=new load=24.55
  中继器时钟: 关 13.529 ms / 开 13.319 ms / 1.02× (3382.2 → 3329.6 ns/tick) 触发 30 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  侦测器时钟: 关 1.915 ms / 开 1.945 ms / 0.98× (478.8 → 486.2 ns/tick) 触发 32 / 直达 31 / 命中 0 / 记录 0 / 停录点 3
  活塞门: 关 11.449 ms / 开 11.287 ms / 1.01× (2862.2 → 2821.8 ns/tick) 触发 13 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  红石线阵列: 关 1293.026 ms / 开 33.403 ms / 38.71× (323256.5 → 8350.7 ns/tick) 触发 333 / 直达 0 / 命中 330 / 记录 2 / 停录点 0
  漏斗链: 关 18.653 ms / 开 19.072 ms / 0.98× (4663.1 → 4768.1 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  物品分类机: 关 26.934 ms / 开 27.408 ms / 0.98× (6733.5 → 6851.9 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  比较器阵列: 关 15.122 ms / 开 15.098 ms / 1.00× (3780.5 → 3774.4 ns/tick) 触发 49 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  互质时钟汇合: 关 93.119 ms / 开 92.897 ms / 1.00× (23279.8 → 23224.2 ns/tick) 触发 76 / 直达 7 / 命中 0 / 记录 0 / 停录点 3
  熔炉阵列: 关 42.050 ms / 开 42.631 ms / 0.99× (10512.5 → 10657.7 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
cache_bench round=4 build=new load=22.83
  中继器时钟: 关 13.468 ms / 开 13.642 ms / 0.99× (3367.1 → 3410.5 ns/tick) 触发 30 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  侦测器时钟: 关 1.920 ms / 开 1.936 ms / 0.99× (480.0 → 484.0 ns/tick) 触发 32 / 直达 31 / 命中 0 / 记录 0 / 停录点 3
  活塞门: 关 11.613 ms / 开 11.404 ms / 1.02× (2903.2 → 2851.0 ns/tick) 触发 13 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  红石线阵列: 关 1309.682 ms / 开 33.651 ms / 38.92× (327420.4 → 8412.7 ns/tick) 触发 333 / 直达 0 / 命中 330 / 记录 2 / 停录点 0
  漏斗链: 关 19.109 ms / 开 19.312 ms / 0.99× (4777.3 → 4828.0 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  物品分类机: 关 27.357 ms / 开 28.123 ms / 0.97× (6839.4 → 7030.8 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  比较器阵列: 关 15.364 ms / 开 15.179 ms / 1.01× (3841.1 → 3794.8 ns/tick) 触发 49 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  互质时钟汇合: 关 93.330 ms / 开 92.281 ms / 1.01× (23332.4 → 23070.2 ns/tick) 触发 76 / 直达 7 / 命中 0 / 记录 0 / 停录点 3
  熔炉阵列: 关 41.666 ms / 开 43.097 ms / 0.97× (10416.4 → 10774.3 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
cache_bench round=4 build=base load=22.83
  中继器时钟: 关 13.565 ms / 开 13.292 ms / 1.02× (3391.2 → 3322.9 ns/tick) 触发 30 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  侦测器时钟: 关 1.924 ms / 开 1.957 ms / 0.98× (481.1 → 489.3 ns/tick) 触发 32 / 直达 31 / 命中 0 / 记录 0 / 停录点 3
  活塞门: 关 11.513 ms / 开 11.059 ms / 1.04× (2878.2 → 2764.7 ns/tick) 触发 13 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  红石线阵列: 关 1327.906 ms / 开 34.001 ms / 39.06× (331976.6 → 8500.1 ns/tick) 触发 333 / 直达 0 / 命中 330 / 记录 2 / 停录点 0
  漏斗链: 关 19.287 ms / 开 20.084 ms / 0.96× (4821.8 → 5021.0 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  物品分类机: 关 26.749 ms / 开 28.448 ms / 0.94× (6687.3 → 7112.0 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  比较器阵列: 关 15.978 ms / 开 15.570 ms / 1.03× (3994.5 → 3892.5 ns/tick) 触发 49 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  互质时钟汇合: 关 96.282 ms / 开 95.020 ms / 1.01× (24070.4 → 23754.9 ns/tick) 触发 76 / 直达 7 / 命中 0 / 记录 0 / 停录点 3
  熔炉阵列: 关 49.346 ms / 开 45.799 ms / 1.08× (12336.6 → 11449.8 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
cache_bench round=5 build=base load=22.83
  中继器时钟: 关 13.466 ms / 开 13.813 ms / 0.97× (3366.4 → 3453.3 ns/tick) 触发 30 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  侦测器时钟: 关 1.887 ms / 开 1.840 ms / 1.03× (471.8 → 460.1 ns/tick) 触发 32 / 直达 31 / 命中 0 / 记录 0 / 停录点 3
  活塞门: 关 11.198 ms / 开 11.273 ms / 0.99× (2799.5 → 2818.2 ns/tick) 触发 13 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  红石线阵列: 关 1283.281 ms / 开 32.816 ms / 39.11× (320820.3 → 8204.0 ns/tick) 触发 333 / 直达 0 / 命中 330 / 记录 2 / 停录点 0
  漏斗链: 关 18.347 ms / 开 18.683 ms / 0.98× (4586.9 → 4670.7 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  物品分类机: 关 26.607 ms / 开 27.006 ms / 0.99× (6651.7 → 6751.4 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  比较器阵列: 关 14.896 ms / 开 15.226 ms / 0.98× (3724.1 → 3806.6 ns/tick) 触发 49 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  互质时钟汇合: 关 92.905 ms / 开 92.612 ms / 1.00× (23226.3 → 23153.1 ns/tick) 触发 76 / 直达 7 / 命中 0 / 记录 0 / 停录点 3
  熔炉阵列: 关 41.614 ms / 开 42.664 ms / 0.98× (10403.6 → 10665.9 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
cache_bench round=5 build=new load=21.48
  中继器时钟: 关 13.395 ms / 开 13.361 ms / 1.00× (3348.8 → 3340.3 ns/tick) 触发 30 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  侦测器时钟: 关 1.835 ms / 开 1.810 ms / 1.01× (458.9 → 452.5 ns/tick) 触发 32 / 直达 31 / 命中 0 / 记录 0 / 停录点 3
  活塞门: 关 11.167 ms / 开 11.427 ms / 0.98× (2791.8 → 2856.7 ns/tick) 触发 13 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  红石线阵列: 关 1288.605 ms / 开 33.857 ms / 38.06× (322151.2 → 8464.2 ns/tick) 触发 333 / 直达 0 / 命中 330 / 记录 2 / 停录点 0
  漏斗链: 关 18.983 ms / 开 19.349 ms / 0.98× (4745.9 → 4837.3 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  物品分类机: 关 27.241 ms / 开 28.154 ms / 0.97× (6810.2 → 7038.4 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12
  比较器阵列: 关 15.045 ms / 开 14.937 ms / 1.01× (3761.2 → 3734.2 ns/tick) 触发 49 / 直达 0 / 命中 0 / 记录 0 / 停录点 0
  互质时钟汇合: 关 92.927 ms / 开 92.362 ms / 1.01× (23231.8 → 23090.5 ns/tick) 触发 76 / 直达 7 / 命中 0 / 记录 0 / 停录点 3
  熔炉阵列: 关 41.871 ms / 开 43.112 ms / 0.97× (10467.8 → 10778.1 ns/tick) 触发 108 / 直达 672 / 命中 0 / 记录 0 / 停录点 12

build=base round=1 scene=pasture-500 threads=1 digest=639de80c9ba21ac4 insn/tick=27133117 cyc/tick=6428388 entity p50=1.463ms p95=6.451ms compute p50=1.333ms p95=5.544ms commit p50=0.129ms p95=0.701ms
build=new round=1 scene=pasture-500 threads=1 digest=639de80c9ba21ac4 insn/tick=26813506 cyc/tick=5878789 entity p50=1.450ms p95=2.252ms compute p50=1.318ms p95=1.998ms commit p50=0.130ms p95=0.229ms
build=base round=1 scene=tower-3x3 threads=1 digest=bf7b94f64229a7f8 insn/tick=54229866 cyc/tick=13455407 entity p50=3.192ms p95=11.085ms compute p50=2.390ms p95=8.511ms commit p50=0.794ms p95=2.587ms
build=new round=1 scene=tower-3x3 threads=1 digest=bf7b94f64229a7f8 insn/tick=54029602 cyc/tick=12199133 entity p50=3.082ms p95=4.409ms compute p50=2.329ms p95=3.084ms commit p50=0.757ms p95=0.876ms
build=base round=1 scene=chase-obstacles threads=1 digest=9f1d910600fb5cf8 insn/tick=22672869 cyc/tick=4349056 entity p50=1.068ms p95=1.636ms compute p50=1.016ms p95=1.583ms commit p50=0.050ms p95=0.078ms
build=new round=1 scene=chase-obstacles threads=1 digest=9f1d910600fb5cf8 insn/tick=22799636 cyc/tick=4307632 entity p50=1.052ms p95=1.652ms compute p50=1.002ms p95=1.606ms commit p50=0.047ms p95=0.068ms
build=new round=2 scene=pasture-500 threads=1 digest=639de80c9ba21ac4 insn/tick=27261888 cyc/tick=5519462 entity p50=1.392ms p95=1.581ms compute p50=1.279ms p95=1.426ms commit p50=0.112ms p95=0.165ms
build=base round=2 scene=pasture-500 threads=1 digest=639de80c9ba21ac4 insn/tick=26897969 cyc/tick=5435077 entity p50=1.379ms p95=1.573ms compute p50=1.263ms p95=1.422ms commit p50=0.112ms p95=0.160ms
build=new round=2 scene=tower-3x3 threads=1 digest=bf7b94f64229a7f8 insn/tick=53992193 cyc/tick=11451905 entity p50=2.889ms p95=3.212ms compute p50=2.198ms p95=2.424ms commit p50=0.688ms p95=0.811ms
build=base round=2 scene=tower-3x3 threads=1 digest=bf7b94f64229a7f8 insn/tick=54191527 cyc/tick=11501584 entity p50=2.902ms p95=3.203ms compute p50=2.218ms p95=2.420ms commit p50=0.683ms p95=0.819ms
build=new round=2 scene=chase-obstacles threads=1 digest=9f1d910600fb5cf8 insn/tick=22729839 cyc/tick=4399773 entity p50=1.073ms p95=1.639ms compute p50=1.025ms p95=1.585ms commit p50=0.049ms p95=0.079ms
build=base round=2 scene=chase-obstacles threads=1 digest=9f1d910600fb5cf8 insn/tick=22707980 cyc/tick=4315004 entity p50=1.054ms p95=1.624ms compute p50=0.999ms p95=1.575ms commit p50=0.048ms p95=0.076ms
build=base round=3 scene=pasture-500 threads=1 digest=639de80c9ba21ac4 insn/tick=26769172 cyc/tick=5820993 entity p50=1.454ms p95=1.825ms compute p50=1.320ms p95=1.612ms commit p50=0.132ms p95=0.217ms
build=new round=3 scene=pasture-500 threads=1 digest=639de80c9ba21ac4 insn/tick=26796715 cyc/tick=5756582 entity p50=1.443ms p95=1.750ms compute p50=1.310ms p95=1.560ms commit p50=0.132ms p95=0.208ms
build=base round=3 scene=tower-3x3 threads=1 digest=bf7b94f64229a7f8 insn/tick=54268387 cyc/tick=12271376 entity p50=3.127ms p95=3.429ms compute p50=2.343ms p95=2.587ms commit p50=0.783ms p95=0.873ms
build=new round=3 scene=tower-3x3 threads=1 digest=bf7b94f64229a7f8 insn/tick=54035027 cyc/tick=12059481 entity p50=3.069ms p95=3.346ms compute p50=2.312ms p95=2.534ms commit p50=0.754ms p95=0.849ms
build=base round=3 scene=chase-obstacles threads=1 digest=9f1d910600fb5cf8 insn/tick=22647739 cyc/tick=4403377 entity p50=1.084ms p95=1.671ms compute p50=1.026ms p95=1.611ms commit p50=0.052ms p95=0.083ms
build=new round=3 scene=chase-obstacles threads=1 digest=9f1d910600fb5cf8 insn/tick=22709305 cyc/tick=4498230 entity p50=1.095ms p95=1.774ms compute p50=1.044ms p95=1.686ms commit p50=0.054ms p95=0.090ms
build=base round=1 scene=pasture-500 threads=7 digest=639de80c9ba21ac4 insn/tick=27250275 cyc/tick=7376887 entity p50=0.490ms p95=0.555ms compute p50=0.353ms p95=0.393ms commit p50=0.135ms p95=0.171ms
build=new round=1 scene=pasture-500 threads=7 digest=639de80c9ba21ac4 insn/tick=27191454 cyc/tick=7851535 entity p50=0.534ms p95=0.680ms compute p50=0.384ms p95=0.526ms commit p50=0.143ms p95=0.185ms
build=base round=1 scene=tower-3x3 threads=7 digest=bf7b94f64229a7f8 insn/tick=55316313 cyc/tick=17735645 entity p50=1.531ms p95=5.382ms compute p50=0.739ms p95=2.747ms commit p50=0.791ms p95=2.313ms
build=new round=1 scene=tower-3x3 threads=7 digest=bf7b94f64229a7f8 insn/tick=54885818 cyc/tick=15986225 entity p50=1.357ms p95=1.620ms compute p50=0.613ms p95=0.777ms commit p50=0.744ms p95=0.859ms
build=base round=1 scene=chase-obstacles threads=7 digest=9f1d910600fb5cf8 insn/tick=23049877 cyc/tick=5461199 entity p50=0.440ms p95=0.682ms compute p50=0.379ms p95=0.610ms commit p50=0.064ms p95=0.090ms
build=new round=1 scene=chase-obstacles threads=7 digest=9f1d910600fb5cf8 insn/tick=23049258 cyc/tick=5370353 entity p50=0.443ms p95=0.676ms compute p50=0.381ms p95=0.608ms commit p50=0.064ms p95=0.087ms
build=new round=2 scene=pasture-500 threads=7 digest=639de80c9ba21ac4 insn/tick=27280888 cyc/tick=7646105 entity p50=0.486ms p95=0.545ms compute p50=0.352ms p95=0.385ms commit p50=0.133ms p95=0.169ms
build=base round=2 scene=pasture-500 threads=7 digest=639de80c9ba21ac4 insn/tick=27429668 cyc/tick=7626643 entity p50=0.475ms p95=0.532ms compute p50=0.347ms p95=0.382ms commit p50=0.127ms p95=0.162ms
build=new round=2 scene=tower-3x3 threads=7 digest=bf7b94f64229a7f8 insn/tick=54952416 cyc/tick=16232930 entity p50=1.337ms p95=1.443ms compute p50=0.631ms p95=0.680ms commit p50=0.703ms p95=0.782ms
build=base round=2 scene=tower-3x3 threads=7 digest=bf7b94f64229a7f8 insn/tick=55195739 cyc/tick=17232692 entity p50=1.504ms p95=1.909ms compute p50=0.711ms p95=1.036ms commit p50=0.793ms p95=0.900ms
build=new round=2 scene=chase-obstacles threads=7 digest=9f1d910600fb5cf8 insn/tick=23073793 cyc/tick=6012096 entity p50=0.536ms p95=1.004ms compute p50=0.464ms p95=0.921ms commit p50=0.074ms p95=0.108ms
build=base round=2 scene=chase-obstacles threads=7 digest=9f1d910600fb5cf8 insn/tick=22950074 cyc/tick=5800569 entity p50=0.482ms p95=0.734ms compute p50=0.410ms p95=0.663ms commit p50=0.066ms p95=0.095ms
build=base round=3 scene=pasture-500 threads=7 digest=639de80c9ba21ac4 insn/tick=27361418 cyc/tick=8020916 entity p50=0.539ms p95=0.671ms compute p50=0.394ms p95=0.505ms commit p50=0.142ms p95=0.184ms
build=new round=3 scene=pasture-500 threads=7 digest=639de80c9ba21ac4 insn/tick=27338402 cyc/tick=7812258 entity p50=0.497ms p95=0.559ms compute p50=0.366ms p95=0.403ms commit p50=0.132ms p95=0.163ms
build=base round=3 scene=tower-3x3 threads=7 digest=bf7b94f64229a7f8 insn/tick=55140174 cyc/tick=15739961 entity p50=1.321ms p95=1.503ms compute p50=0.610ms p95=0.692ms commit p50=0.713ms p95=0.818ms
build=new round=3 scene=tower-3x3 threads=7 digest=bf7b94f64229a7f8 insn/tick=54831573 cyc/tick=17136581 entity p50=2.592ms p95=5.127ms compute p50=1.471ms p95=3.097ms commit p50=0.873ms p95=2.276ms
build=base round=3 scene=chase-obstacles threads=7 digest=9f1d910600fb5cf8 insn/tick=22961979 cyc/tick=7418816 entity p50=1.334ms p95=2.899ms compute p50=1.178ms p95=2.550ms commit p50=0.162ms p95=0.304ms
build=new round=3 scene=chase-obstacles threads=7 digest=9f1d910600fb5cf8 insn/tick=22958874 cyc/tick=7254239 entity p50=1.470ms p95=3.816ms compute p50=1.286ms p95=3.539ms commit p50=0.150ms p95=0.285ms
```

（实体驱动那几行去掉了每行都一样的 `defaults=false mobs alive spread warm ticks` 字段。）`cache_diff` 改前改后四次都是
「合计：0 刻不一致（应为 0）」，十台机器的计数逐字相同，见 `performance-optimizations.md` 62.2。

### 39.4 同一分支的 `oracle --only piston` 失败

起点上 `oracle java --weather clear --only piston` 两种模式都是 7 题失败（10212 题，10075 过，130 排除），全量 0 失败。
`--only` 只换掉了 `Subjects` 的方块名单：USE 题的手持物品照旧随机，目标却全落在活塞一族上，同一个种子抽出的随机流
和题目也跟着变，于是刷子、刷怪蛋、画对着活塞 / 活塞头用的组合多出来。三类失败各有来由：

- **刷子少发 `item_interact_start`（#388、#1495、#2428、#6607、#9070、#9214）**：对拍工具的缺口。`BrushItem.useOn`
  视线打中方块时 `startUsingItem`、发 `ITEM_INTERACT_START`；Bamboo 在游戏层 `player_consume::start_brush` 里做，
  对拍重放只跑方块层。全量里 16 道刷子题的视线都没打中方块，`--only piston` 换出的 6 道打中了。修法：
  `oracle/replay.rs` 在刷子用掉动作时照 `start_brush` 走同一个 `brush::hit`，打中才发。
- **兔子音效的 y 不对（#1033）**：Bamboo 的真缺口。刷怪蛋对着朝下的长活塞头用，兔子生成在上面那格，
  `EntityType.getYOffset` 用 `Shapes.collide` 往下扫。官方长活塞头的形状网格在臂里有一条 1.0 线，`collide` 从实体底面
  所在那一格的下一格找，碰到的就是臂本身，偏移 1.0；Bamboo 逐盒碰撞拿到的是 `toAabbs` 合并后的一整根 0.25..1.25 的臂，
  兔子底面在盒子里面就被跳过，落到底板上（偏移 0.25）。修法：导出器在形状网格的 0 / 1 线上把盒子切开（只影响 6 个长
  活塞头的碰撞形状和 4 个讲台的选中框，并集不变），逐盒碰撞和网格一致。官方活塞推实体
  （`PistonMovingBlockEntity.moveCollidedEntities`）逐盒走的却是 `toAabbs` 原样的盒子，切开后多一个推面，`entity-oracle`
  的 `block push base contact=true` 两帧就不对了；所以导出器另导一份原样盒子 `MERGED_SHAPES`，`shape::push_boxes` 给活塞
  推实体用。
- **`entity_place` 位置不对（#616，起点上那次没出现，偶发）**：对拍工具的问题。官方 `Painting.create` 用实体自己的
  `RandomSource.create()`（nanoTime 播种）从最大面积的候选里挑变体，`BlockOracle` 在 `addFreshEntity` 里给画换种重挑，
  已经把 place 音效挪到了新变体的位置，却没挪在它之前发的 `ENTITY_PLACE`。候选里同时有 1×2 和 2×1 时，这个坐标随
  nanoTime 差半格。修法：`fixPaintingPlaceEvent` 把最后一个 `entity_place` 也挪过去。#616 单跑：修前 3 次 2 败，
  修后 12 次 0 败，去掉这次的调用 6 次 2 败。

### 39.5 改坏确认

- `World::set_block_entity` 改回不管什么方块实体都登记：`only_sculk_block_entities_join_the_listener_table` 在
  `dispatch.rs:732`（漏斗、熔炉不该在表里）失败。
- 区块交付不登记、收回不注销（`column.rs` 两行一起注掉）：`a_sculk_sensor_read_from_disk_hears_vibrations` 在
  「读盘交付的感测体登记」失败，`reclaiming_a_chunk_drops_its_listeners_and_delivery_brings_them_back` 在
  「收回的区块不留监听者」失败，两题各断在自己那一条。
- 形状不切：`a_mob_spawned_into_a_long_piston_head_rests_on_the_grid_line` 得 0.25（应为 1.0）。
- 切了形状但活塞推实体也用切开的盒子（`push_boxes` 之前的样子）：`entity-oracle` 2 处差异，
  `block push base contact=true` 第 1、2 帧。
- `BlockOracle` 去掉 `fixPaintingPlaceEvent` 调用：#616 单跑 6 次 2 败。

### 39.6 验收原文

最终代码 `0dd0e0d3a`（只差文档）：

```text
[fmt] exit 0
[clippy] exit 0 warnings=0
[test] exit 0 6324 passed 0 failed 72 ignored
[loaded] exit 0 2374 passed 0 failed 41 ignored          BAMBOO_TEST_LOADED=1 mc-bamboo-game
[oracle clear] exit 0 total: 10449 cases, 10277 pass, 0 fail, 0 blocked (0 of unported classes, 0 by unported neighbours), 172 excluded
[oracle clear --redstone-cache] exit 0 total: 10449 cases, 10277 pass, 0 fail, 0 blocked (0 of unported classes, 0 by unported neighbours), 172 excluded
[oracle --only piston] exit 0 total: 10212 cases, 10082 pass, 0 fail, 0 blocked (0 of unported classes, 0 by unported neighbours), 130 excluded
[oracle --only piston --redstone-cache] exit 0 total: 10212 cases, 10082 pass, 0 fail, 0 blocked (0 of unported classes, 0 by unported neighbours), 130 excluded
[machine] exit 0 MACHINE RESULT: 0 mismatches
[entity-oracle] exit 0 ENTITY ORACLE: 165 cases, 3593 steps, 0 mismatches
[mob-oracle] exit 1 mob oracle: 238 mismatches                      --show 2000，基线 238
[cache_diff 4000] exit 0 合计：0 刻不一致（应为 0）
[cache_diff 4000 immediate] exit 0 合计：0 刻不一致（应为 0）
[probe 37100] exit 0 PROBE RESULT 1028/1028 checks passed
[probe 37110] exit 0 PROBE RESULT 1028/1028 checks passed           PROBE_ISLANDS=default PROBE_ISLAND_THREADS=default
```

起点上 `--only piston` 两种模式都是 `10212 cases, 10075 pass, 7 fail, 130 excluded`。中途一次全工作区测试在负载 20 以上时
`cartographer_waits_for_the_explorer_offer_and_registers_its_map`（50 秒内等结构搜索）超时失败，最终这次通过。

## 40. 爆炸按一张表一遍处理实体的测量（2026-12-07，分支 `explosion-entity-pass`）

`performance-optimizations.md` 第 63 节的原始数字。机器 14 核（10P + 4E），同机另有别的代理在编译、跑测试，
每行带当时的 1 分钟负载。`base` = 起点 `5b35a9b9e` 的 `crates/` 加上本分支的基准和 `tick_entities_kept` 夹具改动
（同一份补丁），`new` = 本分支。第一组是 `76d6b1c7b`，后两组是 `28cf4c1c7`（物品 / 经验球一次借出）。

### 40.1 命令

```bash
cargo test --release -p mc-bamboo-blocks --lib --no-run   # 两个版本各拷一份测试二进制
# 每一行：先 BENCH_SCAN_ROUNDS=0 只搭场景，再跑 N 次，insn/op = (全程 - 搭场景) / N，周期数同理
BENCH_SCAN_ENTITIES=2000 BENCH_SCAN_ROUNDS=<0|N> BENCH_SCAN_ONLY=<explosion_dense|explosion_blast> \
  /usr/bin/time -l <mc_bamboo_blocks 测试二进制> entity::scan_bench::entity_id_scans --ignored --nocapture --exact
# 奇数轮 base 先、偶数轮 new 先
```

### 40.2 第一版（`76d6b1c7b`），4 轮、每轮 300 次

```text
explosion_dense base round=1 load=23.11 insn/op=26376248 p50=1013792 mean=1026065 allocs/op=790.5
explosion_dense new round=1 load=23.11 insn/op=26474220 p50=1051500 mean=1098639 allocs/op=785.5
explosion_blast base round=1 load=23.11 insn/op=14762550 p50=651500 mean=652785 allocs/op=1890.0
explosion_blast new round=1 load=23.11 insn/op=14786773 p50=643875 mean=644169 allocs/op=1890.0
explosion_dense new round=2 load=23.11 insn/op=26472393 p50=1041875 mean=1054600 allocs/op=785.5
explosion_dense base round=2 load=23.11 insn/op=26358481 p50=1008167 mean=1020984 allocs/op=790.5
explosion_blast new round=2 load=21.58 insn/op=14771402 p50=634375 mean=642246 allocs/op=1890.0
explosion_blast base round=2 load=21.58 insn/op=14765323 p50=638584 mean=642364 allocs/op=1890.0
explosion_dense base round=3 load=21.58 insn/op=26374400 p50=1010042 mean=1022445 allocs/op=790.5
explosion_dense new round=3 load=21.58 insn/op=26461654 p50=1040291 mean=1049061 allocs/op=785.5
explosion_blast base round=3 load=21.58 insn/op=14763282 p50=644708 mean=647331 allocs/op=1890.0
explosion_blast new round=3 load=21.58 insn/op=14770601 p50=631000 mean=641872 allocs/op=1890.0
explosion_dense new round=4 load=21.58 insn/op=26466403 p50=1037959 mean=1053656 allocs/op=785.5
explosion_dense base round=4 load=21.58 insn/op=26378062 p50=1014750 mean=1033951 allocs/op=790.5
explosion_blast new round=4 load=21.58 insn/op=14766086 p50=636500 mean=647281 allocs/op=1890.0
explosion_blast base round=4 load=21.58 insn/op=14768216 p50=644291 mean=649271 allocs/op=1890.0
```

### 40.3 物品 / 经验球一次借出（`28cf4c1c7`），6 轮、每轮 500 次

```text
explosion_dense base round=1 load=29.41 insn/op=26319549 p50=1020416 mean=1034320 allocs/op=729.3
explosion_dense new round=1 load=29.41 insn/op=26276507 p50=1026125 mean=1037858 allocs/op=724.3
explosion_blast base round=1 load=29.41 insn/op=14766850 p50=646000 mean=653193 allocs/op=1891.5
explosion_blast new round=1 load=29.41 insn/op=14767520 p50=640375 mean=647099 allocs/op=1891.5
explosion_dense new round=2 load=29.41 insn/op=26279312 p50=1018750 mean=1033166 allocs/op=724.3
explosion_dense base round=2 load=27.62 insn/op=26319972 p50=1005584 mean=1019467 allocs/op=729.3
explosion_blast new round=2 load=27.62 insn/op=14766362 p50=628625 mean=642821 allocs/op=1891.5
explosion_blast base round=2 load=27.62 insn/op=14770363 p50=642500 mean=648441 allocs/op=1891.5
explosion_dense base round=3 load=27.62 insn/op=26322486 p50=1009875 mean=1035380 allocs/op=729.3
explosion_dense new round=3 load=27.62 insn/op=26279624 p50=1024084 mean=1039896 allocs/op=724.3
explosion_blast base round=3 load=27.62 insn/op=14766726 p50=631500 mean=635810 allocs/op=1891.5
explosion_blast new round=3 load=27.62 insn/op=14765396 p50=638583 mean=643284 allocs/op=1891.5
explosion_dense new round=4 load=27.62 insn/op=26277778 p50=1033042 mean=1045418 allocs/op=724.3
explosion_dense base round=4 load=27.62 insn/op=26317684 p50=1017750 mean=1029784 allocs/op=729.3
explosion_blast new round=4 load=27.62 insn/op=14767306 p50=636625 mean=641072 allocs/op=1891.5
explosion_blast base round=4 load=26.21 insn/op=14766118 p50=652625 mean=652876 allocs/op=1891.5
explosion_dense base round=5 load=26.21 insn/op=26319524 p50=1011917 mean=1026604 allocs/op=729.3
explosion_dense new round=5 load=26.21 insn/op=26276197 p50=1023792 mean=1034920 allocs/op=724.3
explosion_blast base round=5 load=26.21 insn/op=14766801 p50=640042 mean=644312 allocs/op=1891.5
explosion_blast new round=5 load=26.21 insn/op=14765462 p50=634875 mean=639384 allocs/op=1891.5
explosion_dense new round=6 load=26.21 insn/op=26276743 p50=1021167 mean=1030286 allocs/op=724.3
explosion_dense base round=6 load=26.21 insn/op=26319602 p50=1020917 mean=1039233 allocs/op=729.3
explosion_blast new round=6 load=26.21 insn/op=14766573 p50=634125 mean=639466 allocs/op=1891.5
explosion_blast base round=6 load=26.21 insn/op=14764527 p50=638292 mean=641118 allocs/op=1891.5
```

### 40.4 同上，负载 66–80 时带进程周期数，4 轮、每轮 500 次

```text
explosion_dense base round=1 load=65.95 insn/op=26306174 cyc/op=4976302 p50=2380125 mean=3203520 allocs/op=729.3
explosion_dense new round=1 load=67.31 insn/op=26250958 cyc/op=4816779 p50=2257875 mean=2685876 allocs/op=724.3
explosion_blast base round=1 load=67.31 insn/op=14804685 cyc/op=2953164 p50=1410833 mean=1619633 allocs/op=1891.5
explosion_blast new round=1 load=67.31 insn/op=14783921 cyc/op=2904965 p50=1395042 mean=1876755 allocs/op=1891.5
explosion_dense new round=2 load=67.31 insn/op=26308950 cyc/op=4928791 p50=2273125 mean=3093225 allocs/op=724.3
explosion_dense base round=2 load=70.25 insn/op=26344037 cyc/op=4728665 p50=2214333 mean=3044305 allocs/op=729.3
explosion_blast new round=2 load=70.25 insn/op=14792286 cyc/op=2884281 p50=1403250 mean=1861287 allocs/op=1891.5
explosion_blast base round=2 load=70.25 insn/op=14809352 cyc/op=3033592 p50=1434000 mean=2244046 allocs/op=1891.5
explosion_dense base round=3 load=72.63 insn/op=26359295 cyc/op=4843175 p50=2223208 mean=3067099 allocs/op=729.3
explosion_dense new round=3 load=72.63 insn/op=26326681 cyc/op=5047383 p50=2285709 mean=3411616 allocs/op=724.3
explosion_blast base round=3 load=72.63 insn/op=14788866 cyc/op=2921006 p50=1401208 mean=1760515 allocs/op=1891.5
explosion_blast new round=3 load=72.63 insn/op=14796405 cyc/op=2801789 p50=1416458 mean=1650199 allocs/op=1891.5
explosion_dense new round=4 load=76.43 insn/op=26325118 cyc/op=5125790 p50=2265458 mean=3021639 allocs/op=724.3
explosion_dense base round=4 load=76.43 insn/op=26351422 cyc/op=4986849 p50=2226750 mean=2896721 allocs/op=729.3
explosion_blast new round=4 load=76.43 insn/op=14792098 cyc/op=2941376 p50=1414250 mean=1814285 allocs/op=1891.5
explosion_blast base round=4 load=80.40 insn/op=14787796 cyc/op=2925648 p50=1414500 mean=1748861 allocs/op=1891.5
```

### 40.5 新对拍题在起点上的差异

起点代码加上同一份夹具（`entity-oracle` 每次最多报 12 条，`falling_pushed_by_blast` 是临时注释掉 TNT 那题单跑的）：

```text
tnt_pushes_primed_tnt step 4 tnt: x: official 0x4002b942c105b9ec (2.340459354388477), bamboo 0x3ff755c10f9d950c (1.458436070440544)
tnt_pushes_primed_tnt step 4 tnt: y: official 0x4054129fe6a34794 (80.29100957818292), bamboo 0x405418975e1c61b9 (80.38423874637273)
tnt_pushes_primed_tnt step 4 tnt: z: official 0x3fe3604de073422c (0.6055058845323109), bamboo 0x3fe21921be56504f (0.5655678479693139)
tnt_pushes_primed_tnt step 4 tnt: dx: official 0x3feb581d4a18cfb2 (0.854506153793855), bamboo 0xbf843a39b95b3d47 (-0.009876681298378499)
tnt_pushes_primed_tnt step 4 tnt: dy: official 0xbfae3bb770b3e20d (-0.059049351222658066), bamboo 0x3fa08b9f5e40aa50 (0.03231523538155001)
tnt_pushes_primed_tnt step 4 tnt: dz: official 0x3fac043fd00d85d4 (0.05471991934497181), bamboo 0x3f8fe8be788bc88b (0.0155806427514771)
falling_pushed_by_blast step 3 falling: dx: official 0x3fd02d21ab39e41f (0.2527546093111272), bamboo 0x0 (0)
falling_pushed_by_blast step 3 falling: dy: official 0xbfbb81decfca8f07 (-0.10745041440037194), bamboo 0xbfbd81ebbb2834ac (-0.115263684456482)
falling_pushed_by_blast step 3 falling: dz: official 0xbf33a6880d003912 (-0.0002998430400119749), bamboo 0x0 (0)
mob-oracle java --only blast_mixed: mob oracle: 16 mismatches（12 条是 COS_TAB / ASIN_TAB）
blast_mixed_tnt events: official ["minecraft:explode|9@4.5,64.0612500011921,3.5", "minecraft:entity_damage|0@4.5,64.0,11.0", "minecraft:entity_die|1@4.5,64.5,1.03125", "minecraft:entity_damage|-1@-3.0,64.0,3.5", "minecraft:entity_damage|-1@12.0,64.0,3.5"], bamboo ["minecraft:explode|9@4.5,64.0612500011921,3.5", "minecraft:entity_damage|-1@12.0,64.0,3.5", "minecraft:entity_die|1@4.5,64.5,1.03125", "minecraft:entity_damage|0@4.5,64.0,11.0", "minecraft:entity_damage|-1@-3.0,64.0,3.5"]
blast_mixed_creeper_no_grief boat: official [1, 0, 0, 1, 0, 0, 0], bamboo [1, 1105505238, 10, -1, -4634228561000385576, 4571452748251936795, 0]
blast_mixed_creeper_no_grief item: official [1, 5, 0, 0, 0], bamboo [1, 2, 4589161684774654059, 4563451380481542406, 0]
blast_mixed_creeper_no_grief events: official ["minecraft:explode|9@4.5,64.0612500011921,3.5", "minecraft:entity_damage|0@4.5,64.0,11.0"], bamboo ["minecraft:explode|9@4.5,64.0612500011921,3.5", "minecraft:entity_damage|9@12.0,64.0,3.5", "minecraft:entity_damage|0@4.5,64.0,11.0", "minecraft:entity_damage|9@-3.0,64.0,3.5"]
```

### 40.6 改坏确认原文

每处临时改动，编 release 的方块测试二进制和对拍工具跑（`mob-oracle --only <题名>`，13 条里 12 条是 COS_TAB /
ASIN_TAB），改回后见下面的验收。

```text
# 一遍顺序：hurt_entities 里 targets 按「物品 / 经验球在前」稳定排序
test entity::explosion::entity_pass_tests::blast_events_follow_the_list_order_across_kinds ... FAILED
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 1700 filtered out; finished in 0.00s
mob oracle: 13 mismatches
attached_projectile_wither_skull_frame_pop events: official ["minecraft:block_change@4.5,64.5,1.03125", "minecraft:projectile_land@4.5,64.5,1.2125000059604645",
mob oracle: 13 mismatches
blast_mixed_tnt events: official ["minecraft:explode|9@4.5,64.0612500011921,3.5", "minecraft:entity_damage|0@4.5,64.0,11.0", "minecraft:entity_die|1@4.5,64.5,1.
# TNT 被推：blast_target_kind 里点燃的 TNT 返回 None
test entity::explosion::entity_pass_tests::blast_pushes_primed_tnt_falling_blocks_and_flying_arrows ... FAILED
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 1700 filtered out; finished in 0.00s
entity oracle: 12 mismatches
tnt_pushes_primed_tnt step 4 tnt: x: official 0x4002b942c105b9ec (2.340459354388477), bamboo 0x3ff755c10f9d950c (1.458436070440544)
# 物品受伤事件：去掉 tick 里（着火 / 岩浆等）和爆炸里的物品 ENTITY_DAMAGE
test entity::explosion::entity_pass_tests::blast_events_follow_the_list_order_across_kinds ... FAILED
test entity::explosion::entity_pass_tests::items_ignore_wind_charges_and_mob_blasts_without_griefing ... FAILED
test entity::item::tests::lava_hurt_posts_entity_damage_at_the_item ... FAILED
test result: FAILED. 945 passed; 3 failed; 8 ignored; 0 measured; 745 filtered out; finished in 5.67s
mob oracle: 13 mismatches
attached_projectile_wither_skull_frame_pop events: official ["minecraft:block_change@4.5,64.5,1.03125", "minecraft:projectile_land@4.5,64.5,1.2125000059604645",
mob oracle: 13 mismatches
blast_mixed_tnt events: official ["minecraft:explode|9@4.5,64.0612500011921,3.5", "minecraft:entity_damage|0@4.5,64.0,11.0", "minecraft:entity_die|1@4.5,64.5,1.
```

### 40.7 验收原文

本分支 `28cf4c1c7` 上：

```
[fmt] exit 0
[clippy] exit 0 warnings=0
[test] exit 0 workspace: 6318 passed 0 failed 71 ignored
[loaded] exit 0 BAMBOO_TEST_LOADED=1 mc-bamboo-game: 2386 passed 0 failed 40 ignored
[probe 37000] exit 0 PROBE RESULT 1028/1028 checks passed
[probe 37010] exit 0 PROBE RESULT 1028/1028 checks passed
[entity-oracle] exit 0 ENTITY ORACLE: 167 cases, 3663 steps, 0 mismatches
[oracle] exit 0 total: 10449 cases, 10277 pass, 0 fail, 0 blocked (0 of unported classes, 0 by unported neighbours), 172 excluded
[machine] exit 0 MACHINE RESULT: 0 mismatches
[loot-oracle] exit 0 loot oracle: 5561 compared (4007 block, 777 chest, 777 entity, 0 function), 46 excluded, 0 skipped, 0 mismatched
[menu] exit 0 MENU RESULT: 0 mismatches
[entity-data] exit 0 entity-data: not read from an id-only tag (2): minecraft:player minecraft:fishing_bobber
[mob-oracle] exit 1 mob oracle: 237 mismatches
[cache_diff 4000] exit 0 合计：0 刻不一致（应为 0）
[cache_diff 4000 immediate] exit 0 合计：0 刻不一致（应为 0）
```

`entity-data` 的汇总行：`entity-data: 161 official types, 159 compared, 108 pairing items, 1931 reset values (0 on slots with a random official initial value), 623 slots without a reset, 0 mismatches`（上面那行是脚本抓到的另一行）。

`mob-oracle java --show 2000`：

```
起点 5b35a9b9e                                         mob oracle: 238 mismatches
改完第一次跑（frame_pop 没了，多 vehicle_die_boat_lava）     mob oracle: 238 mismatches
该题 Rust 夹具只 tick 船（76d6b1c7b 起），28cf4c1c7 上        mob oracle: 237 mismatches
```

和起点逐行全文比，只少 `attached_projectile_wither_skull_frame_pop events` 一条。

合 main 以后（`687258b26`，main 是 `094926a3f`）全套重跑：

```
[fmt] exit 0
[clippy] exit 0 warnings=0
[test] exit 0 workspace: 6325 passed 0 failed 71 ignored
[loaded] exit 0 BAMBOO_TEST_LOADED=1 mc-bamboo-game: 2390 passed 0 failed 40 ignored
[probe 37000] exit 0 PROBE RESULT 1028/1028 checks passed
[probe 37010] exit 0 PROBE RESULT 1028/1028 checks passed
[entity-oracle] exit 0 ENTITY ORACLE: 167 cases, 3663 steps, 0 mismatches
[oracle] exit 0 total: 10449 cases, 10277 pass, 0 fail, 0 blocked (0 of unported classes, 0 by unported neighbours), 172 excluded
[machine] exit 0 MACHINE RESULT: 0 mismatches
[loot-oracle] exit 0 loot oracle: 5561 compared (4007 block, 777 chest, 777 entity, 0 function), 46 excluded, 0 skipped, 0 mismatched
[menu] exit 0 MENU RESULT: 0 mismatches
[entity-data] exit 0 entity-data: 161 official types, 159 compared, 108 pairing items, 1931 reset values (0 on slots with a random official initial value), 623 slots without a reset, 0 mismatches
[mob-oracle] exit 1 mob oracle: 237 mismatches
[cache_diff 4000] exit 0 合计：0 刻不一致（应为 0）
[cache_diff 4000 immediate] exit 0 合计：0 刻不一致（应为 0）
```

main（`094926a3f`）自己的 `mob-oracle java --show 2000` 是 238，和起点同一批（信息行多了游戏事件计数）；合并后 237，
逐行全文比只少 `attached_projectile_wither_skull_frame_pop events` 一条。

## 41. 跑图时自然刷怪的线程切换（2026-12-13）

在 `48527f690` 上跑 20 人分散飞行，视距 8、8 条区块计算线程、独立 Director，3 秒逐个进服，飞 22 秒。
同机另起 14 个忙进程，开跑时一分钟负载 50.36。仅在诊断构建里给每次自然刷怪标记起止时间、
序号和线程号，记录线程 CPU 时间。取飞行中间约 10 秒的调度轨迹，按线程号相交，
统计每段里进入 `Blocked` 和 `Preempted` 的次数。唤醒后排队的 `Runnable` 与中断单独计时。

进程级切换数在这台机器上不能区分两者。校准时连续主动睡眠 24 次，自愿切换计数仍为 0，
非自愿计数从 18 增到 42。线程轨迹则给出 24 次阻塞、0 次抢占；另一个纯计算区间为 0 次阻塞、
197 次抢占。检查区间内各状态时长之和与区间长度，误差小于 2 微秒的有 222 段，剔除 12 段有缺口的记录。
保留的区间一共 1 次阻塞、2782 次抢占。超过 50 ms 的 5 段均完整，起止标记间耗时包含标记开销。

| 区间序号 | 墙钟 ms | 线程 CPU ms | 阻塞次数 | 抢占次数 | 被抢占 ms |
|---|---:|---:|---:|---:|---:|
| 824 | 83.608208 | 16.856041 | 0 | 42 | 66.745873 |
| 833 | 57.074958 | 13.169292 | 0 | 23 | 43.900291 |
| 891 | 53.932000 | 13.111625 | 0 | 16 | 40.815125 |
| 906 | 68.271833 | 9.860083 | 0 | 4 | 58.406292 |
| 926 | 58.944750 | 12.392959 | 0 | 47 | 46.543540 |

这 5 段有 256.411121 ms 被抢占。第 906 段单次最长抢占达 57.689792 ms，切换次数本身不能推算等待时间。
之前观察到的 145.674834 ms 那一刻没有调度轨迹，无法还原那一刻的切换次数。

### 41.1 每刻等待的线程与进程资源策略

逐条记录入口处的线程号、请求的服务等级和基础优先级。主控、Director、岛线程和实体池都请求了
`QOS_CLASS_USER_INTERACTIVE`。替补线程从共享队列领岛和从私有队列领岛走同一个 `run_worker`，
提优先级的位置在取活循环之前。实际有两条岛线程从共享队列取过任务。
`run_detached_island`、自然刷怪、随机刻和自然刷怪触发的实体入队快照都在这些岛线程上执行。
内联执行时走主控线程。区块计算线程也会构造快照，正常刻的 `poll_io` 和异步小批量收取只拿已完成的结果，
无需等每条计算线程交付。

按第 36 节的启动方法，用同一份无插桩程序交替采用继承的后台资源策略（A）和应用资源策略（B）。
只有服务端的启动策略变化，14 个干扰进程和客户端都不变。20 人分散飞行，每轮 18 秒，视距 8，
8 条区块计算线程，独立 Director。四轮均 20 人进服、0 人掉线，统计从启动到退出清理前的全部完整刻。
额外的优先级探针显示，A 的高优先级请求对应基础优先级 31，B 对应 46，区块计算线程两边均为 31。

| 轮次 | 一分钟负载 | 刻数 | 整刻 p99 ms | 最坏 ms | 超过 50 ms |
|---|---:|---:|---:|---:|---:|
| A1 | 38.41 | 372 | 40.77 | 54.72 | 2 |
| B1 | 50.92 | 386 | 11.79 | 26.57 | 0 |
| A2 | 70.11 | 371 | 33.43 | 43.43 | 0 |
| B2 | 78.24 | 370 | 12.16 | 19.64 | 0 |

进程资源策略会影响线程请求实际能达到的优先级。排查时要同时核对两者。这里保留现有线程设置和启动方式。

## 42. 派岛前的票处理

沿用 §41 的飞行方式，每轮 21 秒。A 保留未分类的进程角色，B 在服务端入口请求默认应用角色。
同一诊断程序，四轮各连入 20 人，掉线均为 0。每刻记录耗时，剔除停服的最后一刻。
表中 `ticket_update` 只统计日志中列出这项的刻，含一刻内多次玩家移动和票到期处理。单位为 ms。

| 轮次 | 开跑负载 | 刻数 | 整刻 p99 | 最坏 | 超过 50 ms | 有票记录的刻数 | 票 p99 | 票峰值 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| A | 30.51 | 441 | 46.60 | 56.94 | 2 | 368 | 1.45 | 7.57 |
| B | 68.58 | 433 | 13.20 | 23.83 | 0 | 357 | 0.69 | 6.71 |
| A | 93.42 | 425 | 49.27 | 70.65 | 4 | 354 | 1.28 | 6.41 |
| B | 85.08 | 432 | 13.63 | 24.42 | 0 | 347 | 0.62 | 6.46 |

在 `DirectorHost::pump` 里逐次标记 `Tickets` 和 `Tick`。全程 1654 次前者最长 2.252 ms，
1731 次后者最长 0.099 ms。按 §41 的方法对齐调度轨迹，四轮分别有 112、193、184、151 次
完整的 `Tickets`，线程 CPU 最高 1.247 ms。其中墙钟最长的一次耗时 1.278 ms，抢占占 0.717 ms。
上次 70.78 ms 的刻里票更新用了 70.11 ms，当时没留线程轨迹，四轮都没有复现，无法判定那一次的原因。

[设计末尾的决定](director-thread-design.md)要求 D4 派岛前不等票。当前世界线程在处理玩家移动时
直接更新票表、传播等级并投信，派岛前收信。要实现 D4 还需转移票表的所有权，处理等级变更和回收
消息跨刻可见的问题。复测没有发现持续几十毫秒的票计算，保留现有派岛时序。

### 42.1 主控等岛的长尾

在同四轮里，把主控等待区间与 `run_detached_island` 区间按时间求交。两者可以跨刻，
同一段岛计算可能覆盖两次等待。下表的等待和峰值线程 CPU 取全程，后两列仅取轨迹完整的岛执行。

| 轮次 | 主控等岛 p99 / 最长 ms | 岛线程 CPU 峰值 ms | 完整段数 | 墙钟超过 25 ms |
|---|---:|---:|---:|---:|
| A | 44.76 / 54.80 | 23.872 | 121 | 6 |
| B | 11.29 / 15.26 | 13.093 | 204 | 0 |
| A | 47.51 / 68.47 | 22.665 | 209 | 21 |
| B | 11.25 / 20.63 | 11.889 | 160 | 0 |

27 段长岛刻共消耗线程 CPU 425.024 ms，被抢占 239.481 ms，唤醒后排队 380.827 ms，
阻塞 18.330 ms。最长的一段墙钟 78.512 ms，CPU 8.858 ms，抢占 46.904 ms，
排队 22.658 ms。也有一次阻塞 14.064 ms，所在刻实体计算 15.24 ms，整刻 35.13 ms。
无法从线程状态单独确定那次阻塞在等谁。每段的运行加中断时间与独立的线程 CPU 读数相差不到 6 µs。
这批长尾里没有单段岛线程用满 25 ms CPU，调整进程角色后两轮都没有超过 25 ms 的等岛记录。

### 42.2 混合驱动追赶时借出宿主

主控在 `catch_up` 里处理完入站消息、挂票、派岛之后，把宿主借给独立 Director。
等到第一个岛交回或到截止时间就收回，再落地。每次等待最多借一次。判死和关服仍会提前收回。
没有岛要等时直接返回。

用 14 个忙进程干扰，A 只在普通轮和刻间借出，B 在追赶时也借出。先给单岛挂一张强制票，
等生成结束，再连续 1024 次给它记一刻欠账。下表按 A/B/A/B 排列。无在途回执时，B 两轮
各取到 1024 次收回记录，最大读数均为 0 µs（向下取整）。

| 轮次 | 负载 | 单次追赶 p50 / p99 / 最长 ns | 追赶内收回次数 |
|---|---:|---:|---:|
| A | 68.74 | 17792 / 180500 / 3419209 | 0 |
| B | 72.82 | 19875 / 51875 / 177750 | 1024 |
| A | 84.32 | 17167 / 40000 / 390709 | 0 |
| B | 117.13 | 19292 / 46208 / 3848667 | 1024 |

再按 §42 的设置飞行，每轮 18 秒，20 人全部连上且无人掉线。每 5 秒报告一次宿主收回时间，
只统计完整报告，涵盖刻间和等岛。每轮剔除停服刻，超过 50 ms 的刻均为 0。

| 轮次 | 负载 | 刻数 | 整刻 p99 / 最长 ms | 各窗口收回 p99 µs | 各窗口收回最长 µs |
|---|---:|---:|---:|---:|---:|
| A | 114.33 | 367 | 10.46 / 19.37 | 8 / 0 / 0 | 63 / 0 / 11 |
| B | 105.57 | 368 | 10.17 / 25.31 | 22 / 0 / 0 | 62 / 0 / 9 |
| A | 106.03 | 366 | 10.66 / 18.96 | 11 / 0 / 0 | 22 / 0 / 43 |
| B | 109.40 | 372 | 10.89 / 20.23 | 18 / 0 / 0 | 40 / 8 / 6 |

为单测追赶窗口，再用诊断构建每 12 次岛执行延迟一次 117 ms，专门制造欠刻。
记录每次追赶等岛期间独立 Director 实际处理的回执数与该窗口的收回时间。
延迟会主动造成超时，以下四轮和上表分开统计。

| 轮次 | 负载 | 追赶等待 / 借出次数 | 处理回执数 | 追赶收回 p99 / 最长 µs | 整刻 p99 / 最长 ms | 超过 50 ms |
|---|---:|---:|---:|---:|---:|---:|
| A | 59.78 | 60 / 0 | 0 | — | 50.93 / 51.56 | 37 |
| B | 79.01 | 60 / 60 | 3376 | 26 / 26 | 50.41 / 51.98 | 36 |
| A | 91.71 | 64 / 0 | 0 | — | 50.25 / 51.46 | 40 |
| B | 92.91 | 62 / 62 | 3205 | 36 / 36 | 51.53 / 52.67 | 39 |

追赶期间能继续消化回执。两组数据都没有显示整刻 p99 稳定下降。收回仍需等正在执行的小批结束，
这次的微秒级等待不能作为过载时的上限。

## 43. 末尾生成阶段与组装共用一次派发

种子 2026，开结构，强加载 5×5，交付 81 柱。A 为原实现，B 为同一份任务完成末尾阶段、组装和网络包体预编码。
`Spawn` 的邻居依赖在派发前已经满足，`Full` 没有新的邻居依赖。两阶段都按原顺序调用生成器。
盘上已有 `Spawn` 的柱子和超平坦模板仅从 `Full` 开始。组装只在装光后按规则快照做生成期刷怪。
收回执时检查派发号和代次，通过后把记录推进到 `Full`。取消时仍交还原盒子。

下表每格按 A/B/A/B 排列。用 `director_pipeline_bench --s0 paced --chunks 5 --seed 2026`，
改 `--threads`，独立线程再加 `--director-thread`。世界耗时为扣除显式等待后的每柱时间。
整刻按最近秩记 p99，这些短轮里样本不足 100 刻时即为最大值。

| 模式和线程 | 开跑负载 | 吞吐（柱/秒） | 世界耗时（ms/柱） | 整刻 p99（ms） |
|---|---|---|---|---|
| tick 1 | 58.41/55.79/48.36/40.32 | 7.671/8.799/7.935/8.707 | 2.2095/0.8575/2.0668/1.1543 | 4.696/1.108/3.725/1.361 |
| tick 8 | 63.34/59.15/59.15/55.13 | 48.537/55.715/45.794/53.554 | 1.3799/0.3717/1.6755/0.5235 | 24.457/3.111/30.501/7.868 |
| tick 13 | 34.18/34.18/32.41/32.37 | 70.137/80.521/72.734/76.261 | 1.3177/0.2595/1.3239/0.3254 | 34.578/1.761/33.096/2.595 |
| thread 8 | 57.11/57.11/53.98/53.98 | 123.887/122.783/80.084/122.433 | 0.1355/0.1578/0.2059/0.1607 | 2.251/2.648/2.447/2.301 |

`tick` 原先在世界线程组装，三档线程数的两轮吞吐均提高。`thread` 原先已在池内组装。
8 线程改用 `--s0 reply` 时吞吐为 124.441/95.030/87.258/136.813 柱/秒。
独立线程另加 `--paced-load-us 35000`，两组吞吐分别为 117.996/71.593/109.368/117.634、
96.311/95.226/72.831/75.128 柱/秒，整刻 p99 分别为 37.046/102.559/37.138/36.256、
41.995/50.015/103.636/80.320 ms。合成负载下新旧都有长尾，未测到稳定的改善。

另用 `--cold --full-only` 导出 25 柱。改前改后各跑 `tick/thread × 1/8 线程 × reply/paced`，
改后再跑三次 8 线程 `tick`，按任务编号打乱回执（种子 1、42、2026）。
每次方块、光照、实体分别为 9830400、1461759、3193 字节，19 组逐字节相同。

## 44. 无池飞行复测

`chunk_worker_threads=0` 表示自动选择。噪声地形、开启结构或使用自定义分层的超平坦会启动计算池。
标准超平坦关闭结构并保留默认分层时，主世界用内联模板，模板已有光照。
仅供测试的无限超平坦跳过加载流水线，没有另一种需要内联计算噪声地形的正常配置。

A 使用新存档，B 使用无存档的 `WorldGenConfig::flat_template()`。两者视距和模拟距离均为 10，
种子 0，玩家在 5 秒内依次登录，分散飞行 24 秒。A 在本地允许离线登录和飞行。
逐轮检查线程列表，均没有区块工作线程。每轮全员登录、无人掉线。
剔除停服存盘刻，按逐刻日志的最近秩记 p99。

| 人数 | 模式 | 开跑负载 | 刻数 | p99 ms | 最长 ms | 超过 50 ms |
|---|---|---:|---:|---:|---:|---:|
| 6 | A | 40.80 | 496 | 5.45 | 8.84 | 0 |
| 6 | B | 34.50 | 482 | 6.09 | 12.68 | 0 |
| 6 | A | 38.22 | 484 | 5.72 | 7.86 | 0 |
| 6 | B | 38.24 | 486 | 5.67 | 10.97 | 0 |
| 20 | A | 34.92 | 462 | 12.99 | 28.63 | 0 |
| 20 | B | 28.77 | 485 | 13.58 | 25.81 | 0 |
| 20 | A | 23.33 | 484 | 13.51 | 15.05 | 0 |
| 20 | B | 18.85 | 485 | 12.68 | 27.94 | 0 |

这 3864 刻内没有发现需要共用预算的长刻。保留按区块数限制交付和收回的规则，
避免引入依赖墙钟的交付差异。此测量覆盖新地图探索，大量读取已有复杂区块时的解码成本仍需另测。
