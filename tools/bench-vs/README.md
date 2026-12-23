# Bamboo / Paper / Folia 同机实测脚本

结果和方法见 [`docs/benchmarks.md`](../../docs/benchmarks.md)。这里只说怎么复现。

## 需要的东西

- macOS（用到 `ps`、`iostat`、`footprint`、`sysctl`；内存的主数是 `ps` 的常驻内存 RSS，`footprint` 只记进原始数据）和系统自带的 `python3`（3.9 起，只用标准库）。
- JDK 25（`JAVA_HOME` 指向它）。
- 仓库根目录先构建：
  ```bash
  cargo dist-server                                   # target/dist/bamboo，正式发行构建
  cargo build --release -p mc-bamboo-loadtest         # target/release/bamboo-loadtest，假玩家
  ```

## 1. 准备目录

```bash
python3 tools/bench-vs/bench.py prepare --root <实测目录>
```

- 建 `<实测目录>/{bamboo,paper,folia}`，写三家一致的 `server.properties` 键（种子、视距、端口
  43001–43003、只绑 127.0.0.1、`online-mode=false` 等，见脚本开头的 `PROPERTIES`）。
- Paper `26.3-277`、Folia `26.3-31` 的 jar 已在目录里就核对 SHA-256，不在就从 PaperMC 的下载地址取，
  再核对。官方 26.3 服务端 jar 同样按地址和 SHA-256 放进各自的 `cache/mojang_26.3.jar`，
  然后用 `-Dpaperclip.patchonly=true` 只打补丁、不启动服务端。
- 脚本**不会**创建、修改或复制 `eula.txt`。Paper、Folia 目录里没有 `eula=true` 时它只提示：
  请你本人阅读 [Minecraft EULA](https://aka.ms/MinecraftEULA)，同意的话自己在
  `<实测目录>/paper/eula.txt`、`<实测目录>/folia/eula.txt` 各写一行 `eula=true`。
  没有这两个文件时 `run` / `suite` 拒绝启动 Paper、Folia。

## 2. 跑

```bash
export JAVA_HOME=<JDK 25>
python3 tools/bench-vs/bench.py suite --root <实测目录> --results <结果目录> --rounds 3
# 只跑一轮一个场景：
python3 tools/bench-vs/bench.py run --root <实测目录> --results <结果目录> \
    --server paper --scenario spread-100 --round 1
```

- 三家顺序跑，从不并发；每轮把三家的先后顺序转一格。
- 每次起服前用 `iostat` 量 5 秒整机忙碌度，高于 `BENCH_BUSY_LIMIT`（缺省 20%，约 2.8 个核；这台机器开着桌面程序时空闲就有 10%–15%）就等，要连续 15 秒都低于它才开跑，最多等 `BENCH_LOAD_WAIT_MAX`（缺省 4 小时）。
- 采样窗口里「别的进程」（整机忙碌减去服务端和假玩家）平均超过 `BENCH_NOISE_LIMIT`（缺省 20%）
  的那一轮作废重跑，最多 `BENCH_MAX_ATTEMPTS`（缺省 10）次；作废的记在 `<结果目录>/rejected.jsonl`。
- 每轮开始前删掉世界目录和 `ops.json`、`usercache.json`，结束后再删一次；`eula.txt`、配置文件、jar 不动。
- `--resume` 跳过已经有 `result.json` 的轮次。
- **线程数对齐 Bamboo 的缺省值（主结果的配置）**：起服前把 Paper / Folia 的 `config/paper-global.yml`
  改两处，停服后还原原文件。
  - `chunk-system.worker-threads` 改成逻辑核数 − 1，等于 Bamboo 区块计算池的缺省。
  - Folia 的 `threaded-regions.threads` 改成核数的一半、2 到 8，等于 Bamboo 岛线程的缺省。
  - 加 `--out-of-box` 时不改，Paper / Folia 用各自开箱的线程数。
- **JVM 参数**：Paper 文档的 [Aikar's flags](https://docs.papermc.io/paper/aikars-flags)，只改堆的开法——
  `-Xms1G -Xmx10G`、去掉 `-XX:+AlwaysPreTouch`，按普通服主的开法；另加 GC 日志。

每轮的目录 `<结果目录>/<场景>/<服务端>/round-N/` 里有：`server.log`（带秒数的服务端输出）、
`client.json` / `client.txt`（假玩家统计）、`gc.log`（Java）、`driver.log`、`result.json`。

## 3. 汇总

```bash
python3 tools/bench-vs/bench.py summarize --results <结果目录> --out docs/bench \
    [--appendix <开箱配置的旧结果目录>]
python3 tools/bench-vs/bench.py tables docs/bench/results.json
```

`summarize` 写 `docs/bench/results.json` 和 `docs/bench/raw/<场景>/<服务端>-round-N.json`（每轮的小体积
原始数据、窗口内逐秒序列、整轮每秒收到的区块数）。`results.json` 里每个场景有每个指标的逐轮值和中位数；
没测或测不了的值 `median` 是 `null`、`runs` 是 `[]`，不写 0。另外每个场景带 `bots_cpu`（假玩家自己的 CPU，
不是服务端指标，所以不放进 `metrics`）和 `rejected_runs`（作废重跑的次数：噪声超标，或服务端中途退出、假玩家过半掉线）。

给了 `--appendix` 时，那个目录的结果放进顶层的 `appendix_out_of_box.scenarios`，原始数据放在
`docs/bench/raw/appendix-out-of-box/`。这组是 2026-12-15 用开箱线程数、`-Xms10G -Xmx10G -XX:+AlwaysPreTouch`
测的，内存和冷启动时间都由预触的堆左右，所以指标里去掉了这几项，原始数据里的内存字段也去掉了。

`tables` 把 `results.json` 印成 `docs/benchmarks.md` 用的 Markdown 表。

## 场景

| id | 假玩家 | 采样窗口 |
|---|---|---|
| `startup-idle` | 一个探针反复尝试进服，进来就走 | 进服时刻；之后 0–60 秒（空载）、70–130 秒（Bamboo 已按缺省暂停 tick，Paper / Folia 开箱不暂停） |
| `explore-20` | 20 名，33 格/秒往 20 个方向飞，脚下区块没到就原地等（`--wait-for-chunks`） | 第 15–75 秒 |
| `spread-50` / `-100` / `-200` | 每 4 人一处，地点隔 128 个区块；自己 `/tp` 到 y=200 等区块，再 `execute ... positioned over` 落地，在 8 格半径里 4.3 格/秒游走 | 最后 60 秒（区块都发完以后；50 / 100 人跑 150 / 180 秒，200 人跑 330 秒） |
| `entities-1000` / `-3000` | 1 名站在出生点，以 100 条/秒发 `summon`，在周围 48×48 格放牛、羊、猪、鸡 | 最后 60 秒 |

需要管理员权限的场景由脚本从控制台发 `op Bot0000` 等。

## 单区块僵尸与高频红石

继续用上面的独立测试目录。三家先各启动一次再停服，生成 `bamboo.toml`、
`config/paper-global.yml` 和 `config/paper-world-defaults.yml`。脚本每轮会清空测试世界。
把下面的路径换成实际的目录，结果另存，避免与七场景的汇总混用。

```bash
export BENCH_VS_ROOT=/path/to/test-root
python3 tools/bench-vs/stress.py crowd 1000 --results /path/to/results
python3 tools/bench-vs/stress.py crowd 2500 --results /path/to/results
python3 tools/bench-vs/stress.py crowd 5000 --results /path/to/results
python3 tools/bench-vs/stress.py clocks 1600 --results /path/to/results
python3 tools/bench-vs/stress.py arrays 128 --results /path/to/results
python3 tools/bench-vs/test_stress.py
```

- `--pilot` 只跑一轮，取 10 秒检查搭建和频率，跳过空闲等待，不计入正式结果。正式跑默认三轮，
  每轮轮换顺序，搭建后预热至少 20 秒，采样 60 秒。默认背景 CPU 上限为 20%。下文的红石测量会单独指定 50% 上限和连续高负载检查。
  可用 `--servers bamboo,paper,folia` 选服。重复同一命令会跳过已验收轮次，换构建或场景参数请换结果目录。
- `crowd` 在区块 (1, 0) 的玻璃围墙内铺开召唤持久化成年僵尸（指定 NBT，跳过随机装备和幼体等出生初始化），固定午夜，关自然生成和拥挤伤害，
  保留 AI 和各服默认推挤上限。生存模式玩家站在中央高台。假玩家每 3 秒在本区域执行
  `execute if entity`，从回复的翻译参数读取框内数量。窗口前后必须各有一次有效计数，期间也必须一致。
  Folia 的全局控制台无法直接遍历该区域实体。
- `clocks` 每台用两个面对面的侦测器驱动 12 格红石线和一盏灯。每层 400 台，层间距 5 格。
  `arrays` 把输出改成中继器驱动的 15×15 阵列，每层 64 台。Bamboo 两种电路均交替测量
  `redstone_cache` 开启和关闭的配置。Paper 和 Folia 各测 VANILLA 和 ALTERNATE_CURRENT。每次停服还原配置。
- `--watch-blocks` 按顺序记录每台最远一格红石线的单格与批量更新。典型时钟每 6 刻有两次切换，
  采样期间每条线收到的更新至少要达到实测刻数的 1/5，避免只成功搭了一部分仍报告满载。
  更新次数是客户端收到的通知数，不能用它反推缓存命中率。
- 每轮 `result.json` 中的 `accepted` 为真才可汇总；`client.entity_counts` 为带时刻的计数，
  `client.watched_changes` 为逐条线路更新数。TPS 沿用 `bench.player_tps`，即按时间包间隔计算，
  Bamboo 还取按玩家加权的岛 TPS 与客户端值中较低的那个。单岛在打印报告时可能还在工作线程上
  （`away`），报告没有人数，此时对同一岛的全部 TPS 报告取均值。正式采样缺少岛报告会作废。

跑完后执行 `python3 tools/bench-vs/stress_report.py /path/to/results`，把逐轮数据和对比图写到
`docs/bench/stress.json`、`docs/bench/stress.svg`，另存一份手机上用的竖排版 `stress-narrow.svg`
（阵列负载图同理）。只统计每组都有三轮合格采样的结果。

只重测 Bamboo 时用独立结果目录和 `--servers bamboo`，汇总命令加 `--bamboo-only`，只写
`stress-bamboo.json`。构建版本和服务器设置应对应到各自的场景。僵尸测试另存游戏时间增量、
Bamboo 岛线程忙碌均值和 Folia 区域 TPS，以区分全局时间与游戏区域实际推进的速度。

### 8,000 台直线时钟

另用一个目录，只比较三种优化配置。先按上文生成基础数据，再执行以下命令。
红石场景的背景负载验收与阵列相同，停服超过 300 秒或进程退出异常也会判为无效。
`clock-pressure.json` 保留每轮的末端更新统计、服务端 CPU、内存、背景负载和停服耗时。

```bash
export RUST_LOG=info BENCH_BUSY_LIMIT=50 BENCH_NOISE_LIMIT=50
python3 tools/bench-vs/stress.py clocks 8000 --optimized --results /path/to/clock-pressure
python3 tools/bench-vs/stress_report.py /path/to/clock-pressure --optimized-clocks
python3 tools/readme-charts/charts.py --no-site
```

### 寻找红石阵列上限

先完成上面的 128 台基准和汇总。沿用相同的构建、地图种子、线程设置和 `BENCH_VS_ROOT`，
升压结果写入单独目录。Bamboo 开启剖析输出，确保能校验实际执行红石的岛刻率。

```bash
export RUST_LOG=info BENCH_BUSY_LIMIT=50 BENCH_NOISE_LIMIT=50
python3 tools/bench-vs/array_limits.py --minimum-peak 3072 --results /path/to/limits --out docs/bench
python3 tools/readme-charts/charts.py --no-site
```

- 红石压测起跑前连续 15 秒整机忙碌度低于 50%，采样期间其他进程平均占用最多 50%。
  另外用每秒的整机忙碌度计算连续 5 个样点的移动平均，峰值高于 90% 则重跑。
  没有保留 5 秒峰值的记录只在背景平均不超过 20% 时纳入。僵尸组仍按 20% 验收。
- macOS 上用 `pmset -g batt` 和 `pmset -g live` 读取供电方式与电源模式，不修改设置。
  每轮启动前和停服后若都读到信息但两次不同，就剔除该轮并重跑。
  汇总同类场景时检查 `power`，发现供电方式或电源模式不同会报错，请将不同模式分目录测量。
  旧记录或无法完整读取时省略该字段。
- 只测 Bamboo 开缓存和 Paper、Folia 的 Alternate Current。每档三轮，轮换执行顺序，每轮使用新世界。
  单独跑一档可用 `stress.py arrays 512 --optimized --results /path/to/limits`。
  重启脚本会跳过已经验收的轮次，切换版本或配置时另用新目录。
- 中心区域每层 8×8 台，轮次内逐台检查末端更新。先测 512 台，如果最高档有任何一轮仍达到 19.90 TPS，
  就再加 512 台。前 20 层沿用 Y=220 至 315，更多阵列从 Y=215 向下排到 120。
  2,560 台以上在 Z 轴两侧按原有 18 格间隔对称增加行，每层每对行增加 16 台。
  原有电路不移动，到 3,840 台仍未全部降速时，脚本会报错。
  `--minimum-peak 3072` 让不同构建测到相同高压档。省略后只按实测结果决定何时停止加压。
- 19.90 TPS 对应满速目标的 99.5%，用于过滤计时误差。三家共九轮都低于此值后，
  在三轮中位数跨过此值的相邻档间插入新档，直到每一处跨越的间隔为 64 台。
  因此结果给出这套电路下的容量区间，区间内的准确界限未测。
- 结果保存为 `docs/bench/array-limits.json`。完整负载图为 `array-limits.svg`，
  `stress.svg` 同时展示 128 台的六种配置和最高档的三种优化配置。

### 核对 CPU 和线程数

同一台机器、相同发行构建，在两份隔离的测试目录里分别设置 `entity_threads = 7` 和
`entity_threads = 1`。前者和 14 核测试机上的自动值一致，后者选择逐个执行的精确驱动。
分别用 `stress.py crowd 5000 --servers bamboo` 指明不同的 `--root` 与 `--results`，
每种设置三轮。运行期间保持红石缓存关闭，服务端和假玩家分进程计量。
窗口内服务端 CPU 时间增量除以实际采样秒数即 `cpu_cores`，假玩家对应 `bot_cpu_cores`。
`cpu_cores × 100 / 逻辑核数` 给出整机 CPU 时间占比，不能据此推算功耗。
`stage_mean_ms` 读取完整落入窗口的剖析报告，各阶段按实际样本数加权。

### 检查每只僵尸是否还在运行 AI

[诊断补丁](zombie-activity.patch)只用于上述 5,000 只僵尸场景。它在每只僵尸完成
`server_ai_step` 后记录一次。见到围墙内 5,000 个不同的 UUID 后等 200 刻，记录起始位置，再跟踪 1,200 刻。
逐只比较岛的游戏刻、实体自身的刻数、水平坐标和目标。输出只有按 UUID 排序后的序号，不包含 UUID。
诊断会加锁并写文件，不能把该次 TPS 用于正式性能对比。

在干净的压测工作树中执行，先按上面的说明准备服务端、机器人和测试目录。单独编译诊断版后立即撤下补丁。
脚本的 `--results` 目录要与正式结果分开。

```bash
git apply --check tools/bench-vs/zombie-activity.patch
git apply tools/bench-vs/zombie-activity.patch
cargo dist-server --locked --target-dir target/audit
git apply -R tools/bench-vs/zombie-activity.patch
export BAMBOO_ZOMBIE_CSV="$PWD/target/zombies.csv"
python3 tools/bench-vs/stress.py crowd 5000 --servers bamboo --rounds 1 \
    --bamboo-bin "$PWD/target/audit/dist/bamboo" --results "$PWD/target/crowd-diagnostic"
python3 tools/bench-vs/zombie_activity.py "$BAMBOO_ZOMBIE_CSV"
```

`full` 为全速档刻数，`decisions` 表示进入决策分支，`player_target` 为当前目标能解析为玩家的刻数。
`path` 表示导航有未走完的路径，`input` 表示存在移动输入或跳跃意图。
`steps_ge_1mm` 统计相邻两次采样水平位移至少 0.001 格的次数，`max_offset` 为离起点最远的水平距离，
`travel` 为每步水平距离之和。`gaps` 非零表示岛或实体的相邻采样刻号不连续。

第二轮增加碰撞观测。每刻在处理移动时记录是否有非零水平请求（任一轴绝对值大于 1e-6），
是否发生水平碰撞且实际水平位移小于 1e-9 格。按僵尸的碰撞箱半宽和墙的内沿判断是否贴墙，
两轴均贴墙记为角落。脚本也读取上一刻的推挤计数，达到 8 时计入 `push_cap`。
两轮原始记录分别在 [AI 和位移](../../docs/bench/zombies-5000.csv) 与
[补充碰撞记录](../../docs/bench/zombies-5000-collision.csv)，脚本兼容两种列格式。
