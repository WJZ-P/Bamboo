<div align="center">

<img src="assets/readme/logo.svg" width="96" alt="" />

<img src="assets/readme/wordmark.svg" width="480" alt="BAMBOO" />

**用 Rust 从零写的 Minecraft Java 26.3 服务端**

按岛多线程 · 和官方代码逐位对拍 · 原生和 WASM 插件 · 像素风桌面控制台

<img src="assets/readme/badges/minecraft.svg" alt="Minecraft Java 26.3" />
<img src="assets/readme/badges/protocol.svg" alt="protocol 777" />
<img src="assets/readme/badges/rust.svg" alt="Rust 1.96+" />
<img src="assets/readme/badges/license.svg" alt="license AGPL-3.0" />
<img src="assets/readme/badges/tests.svg" alt="tests" />
<img src="assets/readme/badges/oracles.svg" alt="vanilla oracles" />

中文 · [English](README.en.md) · [项目网页](https://wjz-p.github.io/Bamboo/)

</div>

Bamboo 是一个个人开源项目：不含官方代码，从协议、区块、生物 AI 到世界生成都用 Rust 重新写，
目标是和官方 26.3 服务端行为一致，同时把多核用起来。还在开发中，覆盖不完整的地方逐条记在
[已知限制](docs/known-limitations.md)里。

## 亮点

<table>
<tr>
<td width="33%" valign="top">
<img src="assets/readme/icons/relay.svg" width="32" alt="" /><br />
<b>按岛并行</b><br />
相距远的玩家各自成岛，交给岛线程并行推进；岛内的实体再分批并行，3000 个掉落物的压力场景里 8 线程快 4.0 倍。
<a href="docs/design.md">设计</a> · <a href="docs/performance-optimizations.md#5-实体并行驱动8-线程从快-18-倍到快-40-倍">实测</a>
</td>
<td width="33%" valign="top">
<img src="assets/readme/icons/gem.svg" width="32" alt="" /><br />
<b>和官方逐位对拍</b><br />
85 个对拍子命令在进程内调用官方 26.3 的代码出题、比答案：方块、光照、世界生成、战利品、菜单、生物逐刻状态……完整验证实跑 <code>cargo test</code>，7700+ 个测试全部通过。
<a href="docs/upgrading.md">对拍工具</a> · <a href="docs/bench/project-stats.json">怎么数的</a>
</td>
<td width="33%" valign="top">
<img src="assets/readme/icons/shield.svg" width="32" alt="" /><br />
<b>内存安全，没有 GC</b><br />
Rust 写成，没有垃圾回收停顿。一份可变状态同一时刻只有一个所有者，靠所有权在编译期保证，而不是运行时检查。
<a href="docs/folia.md#0-结论">为什么这样设计</a>
</td>
</tr>
<tr>
<td width="33%" valign="top">
<img src="assets/readme/icons/bolt.svg" width="32" alt="" /><br />
<b>开箱就是性能模式</b><br />
远处生物降频、推挤上限 8、区块生成线程按核数自动定。哪一项想回到官方做法，在 <code>bamboo.toml</code> 里设成 0 或 1 就行。
<a href="docs/running.md#缺省是性能优先">取舍清单</a>
</td>
<td width="33%" valign="top">
<img src="assets/readme/icons/plugin.svg" width="32" alt="" /><br />
<b>原生 + WASM 插件</b><br />
C ABI 1.3 开发版支持区域快照、可取消任务和背包多格原子更新，附 Rust SDK 和模板。WASM 组件插件跑在沙箱里，碰不到进程内存、文件和网络，超时或出错只停用它自己。
<a href="docs/plugin-guide.md">插件教程</a>
</td>
<td width="33%" valign="top">
<img src="assets/readme/icons/terminal.svg" width="32" alt="" /><br />
<b>像素风桌面控制台</b><br />
起停服务器、实时 CPU 和内存、日志和命令、玩家、插件、设置一个窗口里搞定；背景是 WebGL2 现算的方块世界。
<a href="#桌面控制台">截图</a>
</td>
</tr>
</table>

## 性能

### 后续复测

- [200 人分散走动](docs/performance-optimizations.md#658-复测)的 Bamboo 单独复测中，主控平均耗时从 38.62 降至 12.18 ms，命令往返 p99 从 155.44 降至 58.21 ms，TPS 达到 20.00。
- [单区块拥挤和高频红石](docs/benchmarks.md#补测单区块僵尸和高频红石2026-12-16-至-17-日)中，5,000 只僵尸时 Bamboo、Paper、Folia 分别为 20.00、3.70、3.56 TPS。128 台红石阵列时，Bamboo 开缓存为 9.90 TPS，关缓存为 13.99。Paper、Folia 的 Alternate Current 都达到 20 TPS。

下面七个场景保留当时三家同测的结果，使用的是主控优化前的 Bamboo。

### 和 Paper、Folia 同机对比

在一台 Apple M4 Pro（14 核：10 个性能核 + 4 个能效核）、48 GB 内存、macOS 27.2 的机器上依次实测。线程数对齐：Paper / Folia 的区块工作线程设成 13 条、Folia 的 tick 线程设成 7 条，和 Bamboo 缺省一样。Java 堆初始 1 GB、上限 10 GB、不预触。每个场景每家跑 3 轮取中位数，假玩家和服务端在同一台机器上。方法、每一轮的原始数字和全部可比性限制见 [docs/benchmarks.md](docs/benchmarks.md)。

- **冷启动 1.5 秒**能进服，Paper 6.8 秒，Folia 6.1 秒。空载 60 秒后，Bamboo 常驻内存 413 MiB、CPU 1.1% 单核；Paper 1438 MiB、8.3%；Folia 1247 MiB、4.3%。
- **跑图不掉刻**：20 名玩家匀速飞，Bamboo 一直是 20 TPS，Paper / Folia 掉到 8.4 / 8.5，玩家会觉得卡。但 Bamboo 每秒送出的区块比它们少：580 对 729 / 772，Paper / Folia 多 26%–33%。
- **玩家分散**：100 人时 Paper 掉到 14.6，Bamboo 和 Folia 仍是 20；200 人时 Paper 只有 1.78。200 人时 Folia 比 Bamboo 好：20.00 对 19.83 TPS，命令往返 p99 52 对 159 毫秒。
- **常驻内存每个场景都是 Bamboo 最少**，约为 Java 两家的 30%–50%：200 人时 Bamboo 5.3 GB，Paper 10.8 GB，Folia 10.3 GB。这里面有 Java 堆开法的因素：堆上限 10 GB 时，G1 会让堆长大、攒一批垃圾再回收，空出来的内存也不急着还给系统。200 人时 Java 两家每次 GC 后剩下的堆约 6.6–6.9 GB，Bamboo 的常驻内存比它还小。堆上限设小一点，Java 的常驻内存会更小、GC 更频繁，这次没有量。
- **短板**：命令在刻边界才处理，人少时 p99 也有 55–66 毫秒，Paper 主线程闲着时收到就处理。CPU 没有明显优势：50 人时三家差不多，100 人时 Bamboo 少约 14%，生物场景的差距在轮与轮的波动里。Bamboo 实现的原版功能也比 Paper 少，没实现的部分不花 CPU。

开箱线程数下的旧结果（Paper / Folia 只有 3 条区块工作线程，Folia 只有 1 条 tick 线程）放在下面折叠的附录里。

<!-- readme-charts:vs:start -->

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-overview-zh-dark.svg">
  <img src="assets/readme/vs-overview-zh-light.svg" alt="Bamboo 对 Paper、Folia：每项指标差几倍" width="100%">
</picture>

<details>
<summary>全部指标的中位数</summary>

线程数对齐、Java 堆初始 1 GB 上限 10 GB 不预触，每个场景 3 轮取中位数。「—」表示没有这一项：Bamboo 没有 Java 堆。

| 场景 | 指标 | Bamboo | Paper | Folia |
|---|---|---:|---:|---:|
| 启动和空载 | 冷启动到能进服（s ↓） | **1.48** | 6.78 | 6.06 |
| 启动和空载 | 刚能进服时的常驻内存（进服后 0.5 秒）（MiB ↓） | **396** | 1,429 | 1,235 |
| 启动和空载 | 空载 60 秒 CPU（% 单核 ↓） | **1.09** | 8.27 | 4.32 |
| 启动和空载 | 空载 60 秒后的常驻内存（MiB ↓） | **413** | 1,438 | 1,247 |
| 启动和空载 | 到空载 60 秒为止最近一次 GC 后在用的堆（只有 Java）（MiB ↓） | — | 371 | 414 |
| 启动和空载 | 空服 70–130 秒的 CPU（只有 Bamboo 开箱会暂停 tick）（% 单核 ↓） | **0.08** | 4.12 | 0.68 |
| 20 名玩家飞行跑图 | 每秒送达区块（chunk/s ↑） | 580 | 729 | **772** |
| 20 名玩家飞行跑图 | 等区块停在原地的时间占比（% ↓） | 0.00 | 0.00 | 0.00 |
| 20 名玩家飞行跑图 | 每个核每秒送达区块（chunk/s ↑） | 63.8 | 64.6 | **66.5** |
| 20 名玩家飞行跑图 | TPS（玩家看到的）（tick/s ↑） | **20.0** | 8.35 | 8.54 |
| 20 名玩家飞行跑图 | 服务端 CPU（% 单核 ↓） | **894** | 1,136 | 1,142 |
| 20 名玩家飞行跑图 | 常驻内存（窗口内峰值）（MiB ↓） | **4,064** | 10,186 | 10,416 |
| 20 名玩家飞行跑图 | GC 后在用的堆（窗口内最大，只有 Java）（MiB ↓） | — | 7,448 | 7,436 |
| 50 名玩家分散走动 | TPS（玩家看到的）（tick/s ↑） | 20.0 | 20.0 | 20.0 |
| 50 名玩家分散走动 | 服务端 CPU（% 单核 ↓） | **88.3** | 88.4 | 90.2 |
| 50 名玩家分散走动 | 常驻内存（窗口内峰值）（MiB ↓） | **1,853** | 4,309 | 4,212 |
| 50 名玩家分散走动 | GC 后在用的堆（窗口内最大，只有 Java）（MiB ↓） | — | 1,980 | 2,032 |
| 50 名玩家分散走动 | 最慢一名玩家看到的 TPS（tick/s ↑） | 20.0 | 20.0 | 20.0 |
| 50 名玩家分散走动 | 网络层往返 p99（ping/pong）（ms ↓） | 0.52 | 1.14 | **0.41** |
| 50 名玩家分散走动 | 命令往返 p99（经主线程）（ms ↓） | 65.9 | **21.8** | 57.0 |
| 100 名玩家分散走动 | TPS（玩家看到的）（tick/s ↑） | **20.0** | 14.6 | **20.0** |
| 100 名玩家分散走动 | 服务端 CPU（% 单核 ↓） | **131** | 153 | 152 |
| 100 名玩家分散走动 | 常驻内存（窗口内峰值）（MiB ↓） | **2,816** | 6,444 | 6,341 |
| 100 名玩家分散走动 | GC 后在用的堆（窗口内最大，只有 Java）（MiB ↓） | — | 3,476 | 3,487 |
| 100 名玩家分散走动 | 最慢一名玩家看到的 TPS（tick/s ↑） | **20.0** | 14.6 | **20.0** |
| 100 名玩家分散走动 | 网络层往返 p99（ping/pong）（ms ↓） | **0.50** | 4.11 | 0.72 |
| 100 名玩家分散走动 | 命令往返 p99（经主线程）（ms ↓） | 81.1 | 87.7 | **52.6** |
| 200 名玩家分散走动 | TPS（玩家看到的）（tick/s ↑） | 19.8 | 1.78 | **20.0** |
| 200 名玩家分散走动 | 服务端 CPU（% 单核 ↓） | 276 | **165** | 314 |
| 200 名玩家分散走动 | 常驻内存（窗口内峰值）（MiB ↓） | **5,325** | 10,805 | 10,291 |
| 200 名玩家分散走动 | GC 后在用的堆（窗口内最大，只有 Java）（MiB ↓） | — | 6,640 | 6,856 |
| 200 名玩家分散走动 | 最慢一名玩家看到的 TPS（tick/s ↑） | 19.8 | 1.77 | **20.0** |
| 200 名玩家分散走动 | 网络层往返 p99（ping/pong）（ms ↓） | **1.63** | 4.27 | 1.81 |
| 200 名玩家分散走动 | 命令往返 p99（经主线程）（ms ↓） | 159 | 1,114 | **52.1** |
| 出生点附近 1000 只家畜 | TPS（玩家看到的）（tick/s ↑） | 20.0 | 20.0 | 20.0 |
| 出生点附近 1000 只家畜 | 服务端 CPU（% 单核 ↓） | **27.2** | 29.1 | 30.0 |
| 出生点附近 1000 只家畜 | 常驻内存（窗口内峰值）（MiB ↓） | **535** | 1,699 | 1,466 |
| 出生点附近 1000 只家畜 | GC 后在用的堆（窗口内最大，只有 Java）（MiB ↓） | — | 462 | 464 |
| 出生点附近 1000 只家畜 | 命令往返 p99（经主线程）（ms ↓） | 55.1 | **5.96** | 55.7 |
| 出生点附近 3000 只家畜 | TPS（玩家看到的）（tick/s ↑） | 20.0 | 20.0 | 20.0 |
| 出生点附近 3000 只家畜 | 服务端 CPU（% 单核 ↓） | **49.6** | 57.8 | 56.1 |
| 出生点附近 3000 只家畜 | 常驻内存（窗口内峰值）（MiB ↓） | **588** | 1,699 | 1,498 |
| 出生点附近 3000 只家畜 | GC 后在用的堆（窗口内最大，只有 Java）（MiB ↓） | — | 499 | 501 |
| 出生点附近 3000 只家畜 | 命令往返 p99（经主线程）（ms ↓） | 57.5 | **0.53** | 35.6 |

常驻内存三家用同一方法量。Java 两家的堆初始 1 GB、上限 10 GB、不预触：G1 会让堆长大、攒一批垃圾再回收，空出来的内存也不急着还给系统；堆上限设小一点，Java 的常驻内存会更小，GC 更频繁，这次没有量。

</details>

<details>
<summary>附录：开箱线程数下的旧结果</summary>

附录，不是主结果：Paper / Folia 用各自开箱的线程数（区块工作线程 3 条，Folia 的 tick 线程 1 条），2026-12-15 测，Bamboo 是 main @ bea87b2c8。那一轮 Java 堆是 -Xms10G -Xmx10G 加 AlwaysPreTouch，内存和冷启动时间都由它左右，所以这里只留 TPS、区块吞吐、延迟和 CPU。

| 场景 | 指标 | Bamboo | Paper | Folia |
|---|---|---:|---:|---:|
| 启动和空载 | 空载 60 秒 CPU（% 单核 ↓） | **0.86** | 6.23 | 3.34 |
| 启动和空载 | 空服 70–130 秒的 CPU（只有 Bamboo 开箱会暂停 tick）（% 单核 ↓） | **0.08** | 3.87 | 0.58 |
| 20 名玩家飞行跑图 | 每秒送达区块（chunk/s ↑） | **573** | 81.8 | 80.4 |
| 20 名玩家飞行跑图 | 等区块停在原地的时间占比（% ↓） | **0.06** | 27.9 | 24.6 |
| 20 名玩家飞行跑图 | 每个核每秒送达区块（chunk/s ↑） | **62.7** | 22.8 | 22.6 |
| 20 名玩家飞行跑图 | TPS（玩家看到的）（tick/s ↑） | 20.0 | 20.0 | 20.0 |
| 20 名玩家飞行跑图 | 服务端 CPU（% 单核 ↓） | 913 | 360 | **356** |
| 50 名玩家分散走动 | TPS（玩家看到的）（tick/s ↑） | 20.0 | 20.0 | 20.0 |
| 50 名玩家分散走动 | 服务端 CPU（% 单核 ↓） | 92.8 | 84.1 | **78.7** |
| 50 名玩家分散走动 | 最慢一名玩家看到的 TPS（tick/s ↑） | 20.0 | 20.0 | 20.0 |
| 50 名玩家分散走动 | 网络层往返 p99（ping/pong）（ms ↓） | 0.73 | 2.07 | **0.32** |
| 50 名玩家分散走动 | 命令往返 p99（经主线程）（ms ↓） | 65.2 | **23.3** | 50.6 |
| 100 名玩家分散走动 | TPS（玩家看到的）（tick/s ↑） | **20.0** | 14.5 | **20.0** |
| 100 名玩家分散走动 | 服务端 CPU（% 单核 ↓） | 135 | 146 | **134** |
| 100 名玩家分散走动 | 最慢一名玩家看到的 TPS（tick/s ↑） | **20.0** | 14.4 | **20.0** |
| 100 名玩家分散走动 | 网络层往返 p99（ping/pong）（ms ↓） | 0.61 | 3.59 | **0.55** |
| 100 名玩家分散走动 | 命令往返 p99（经主线程）（ms ↓） | 80.9 | 80.3 | **52.4** |
| 200 名玩家分散走动 | TPS（玩家看到的）（tick/s ↑） | **19.5** | 2.35 | 9.69 |
| 200 名玩家分散走动 | 服务端 CPU（% 单核 ↓） | 282 | **165** | 167 |
| 200 名玩家分散走动 | 最慢一名玩家看到的 TPS（tick/s ↑） | **19.5** | 2.35 | 9.65 |
| 200 名玩家分散走动 | 网络层往返 p99（ping/pong）（ms ↓） | **1.39** | 9.17 | 1.71 |
| 200 名玩家分散走动 | 命令往返 p99（经主线程）（ms ↓） | 191 | 598 | **114** |
| 出生点附近 1000 只家畜 | TPS（玩家看到的）（tick/s ↑） | 20.0 | 20.0 | 20.0 |
| 出生点附近 1000 只家畜 | 服务端 CPU（% 单核 ↓） | 31.2 | 28.3 | **27.2** |
| 出生点附近 1000 只家畜 | 命令往返 p99（经主线程）（ms ↓） | 54.9 | **7.51** | 43.1 |
| 出生点附近 3000 只家畜 | TPS（玩家看到的）（tick/s ↑） | 20.0 | 20.0 | 20.0 |
| 出生点附近 3000 只家畜 | 服务端 CPU（% 单核 ↓） | 53.6 | **47.6** | 48.7 |
| 出生点附近 3000 只家畜 | 命令往返 p99（经主线程）（ms ↓） | 59.8 | **0.35** | 40.7 |

</details>

<details>
<summary>每个场景的详细图</summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-startup-idle-zh-dark.svg">
  <img src="assets/readme/vs-startup-idle-zh-light.svg" alt="启动和空载" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-explore-20-zh-dark.svg">
  <img src="assets/readme/vs-explore-20-zh-light.svg" alt="20 名玩家飞行跑图" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-spread-50-zh-dark.svg">
  <img src="assets/readme/vs-spread-50-zh-light.svg" alt="50 名玩家分散走动" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-spread-100-zh-dark.svg">
  <img src="assets/readme/vs-spread-100-zh-light.svg" alt="100 名玩家分散走动" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-spread-200-zh-dark.svg">
  <img src="assets/readme/vs-spread-200-zh-light.svg" alt="200 名玩家分散走动" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-entities-1000-zh-dark.svg">
  <img src="assets/readme/vs-entities-1000-zh-light.svg" alt="出生点附近 1000 只家畜" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-entities-3000-zh-dark.svg">
  <img src="assets/readme/vs-entities-3000-zh-light.svg" alt="出生点附近 3000 只家畜" width="100%">
</picture>

</details>

<!-- readme-charts:vs:end -->

### Bamboo 自己的优化

下面每个数字都是仓库文档里记下的实测，改前和改后在同一台机器、同一时间段交替测量。

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/internal-zh-dark.svg">
  <img src="assets/readme/internal-zh-light.svg" alt="Bamboo 自己的优化前后对比" width="100%">
</picture>

出处：
[存盘卡顿](docs/performance-optimizations.md#49-已有大存档的读写读档少扫几遍落盘少刷几次盘换-zlib-后端2026-12-04分支-perf-large-save) ·
[熔炉休眠](docs/performance-optimizations.md#7g-会动的方块实体按事件休眠400-台熔炉-748819-µs--4850-µs--刻) ·
[寻路缓存](docs/performance-optimizations.md#47-生物热路径寻路缓存推挤查询并行发布掉落物合并寻邻2026-12-04分支-perf-mobs) ·
[地表和雕刻器](docs/performance-optimizations.md#10-地表和雕刻器122-ms--17-ms--区块) ·
[抢 CPU 时跑图](docs/performance-optimizations.md#59-单人跑图的-cant-keep-up刻里的活不重是每刻要等的线程排不上2026-12-06分支-explore-lag) ·
[插件同步裁决](docs/plugin-api.md#生产实现的交替测量) ·
[跑新地图](docs/performance-optimizations.md#48-新地图探索生成流水线拆开计分和逐项优化2026-12-04分支-perf-worldgen) ·
[地形缓存](docs/performance-optimizations.md#14-地形缓存改成全进程共用一份按字节封顶8-线程-rss-4882--2042-mb)。
全部优化和复现方法见 [performance-optimizations.md](docs/performance-optimizations.md)，测量工具见 [profiling.md](docs/profiling.md)。
图由 [`tools/readme-charts`](tools/readme-charts/charts.py) 从 [`docs/bench/bamboo-internal.json`](docs/bench/bamboo-internal.json) 生成。

## 架构

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/architecture-zh-dark.svg">
  <img src="assets/readme/architecture-zh-light.svg" alt="Bamboo 的线程架构：连接任务、主控、岛、Director、计算池和文件线程" width="100%">
</picture>

- **连接任务**跑在 tokio 上，只管协议、编解码和心跳，世界状态一概不碰。
- **主控**持有全局状态，每刻把岛派给岛线程，到点收回；岛线程数缺省是逻辑核数的一半，限制在 2 到 8。
- **岛**持有自己那片区块里的方块、玩家、实体、光照和随机源；跨岛的事只发消息，不共享可变状态。
- **Director** 每个维度一个，管区块票和加载流水线；生成、解析、编码交给计算池，磁盘读写交给文件线程。

细节见 [design.md](docs/design.md)、[多区域推进](docs/multi-region-tick-design.md)、[岛的实施计划](docs/island-implementation-plan.md)，
和 Folia 的区别见 [folia.md](docs/folia.md)，crate 划分见 [architecture.md](docs/architecture.md)。

## 能玩什么

- **三个维度**：主世界、下界、末地；新世界默认 `normal` 噪声地形和结构，`level-type=flat` 改超平坦。
- **生存**：建造、采集、合成、交易、进度；箱子、活塞、告示牌、书和讲台；物品捡起和丢出。
- **生物**：逐个照官方 AI 移植并逐刻对拍，从牛羊到村民的大脑、日程和交易，袭击、监守者、凋灵、末影龙。
- **红石**：红石线、活塞、漏斗、命令方块，热点电路有触发级缓存。
- **命令和数据包**：Brigadier 风格的命令树和选择器，`/execute`，数据包、函数、`/reload` 换代。
- **存档**：官方 26.3 的 Anvil 布局；崩溃测试收尾时用官方 codec 把整个世界目录读一遍。
- **联网**：正版验证和加密，BungeeCord / Velocity 代理转发，资源包推送，GameSpy4 查询。
- **运维**：日志归档、崩溃报告、两份配置文件（`server.properties` 照官方，`bamboo.toml` 放 Bamboo 自己的项）。

逐项说明在 [features.md](docs/features.md)，存档细节在 [saves.md](docs/saves.md)，还没做完的在 [known-limitations.md](docs/known-limitations.md)。

## 桌面控制台

<img src="assets/readme/app-overview.webp" alt="桌面控制台总览页：像素风的方块世界背景、启停按钮、在线人数、运行时长、CPU 和内存" width="100%" />

<table>
<tr>
<td width="50%"><img src="assets/readme/app-console.webp" alt="控制台页：CPU、内存曲线和日志、命令输入" /></td>
<td width="50%"><img src="assets/readme/app-settings.webp" alt="设置页：官方设置和 Bamboo 优化设置" /></td>
</tr>
<tr>
<td align="center">控制台：曲线、日志、命令</td>
<td align="center">设置：每项写明用途和默认值</td>
</tr>
</table>

截图来自浏览器预览，数据由开发用的假后端生成（`pnpm dev`，见 [running.md](docs/running.md)）。
贴图、图标、字标和头像都是代码里画的，没有用游戏素材。

## 插件

| | 原生插件 | WASM 组件插件 |
|---|---|---|
| 接口 | [C ABI 1.3（开发版）](docs/plugin-api-1.3.md)，[头文件](crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h) | WIT 包 `bamboo:plugin@1.3.0`，由 C ABI 生成 |
| 语言 | Rust SDK 和[模板](tools/plugin-template)，或任何能导出 C 函数的语言 | Rust、C 等能编成 `wasm32-wasip2` 组件的语言 |
| 分发 | 每个平台一份动态库 | 一份 `.wasm` 到处用 |
| 隔离 | 和服务端同一进程 | 沙箱：碰不到进程内存、文件和网络；回调 5 ms CPU 预算，超时或 trap 只停用这一个 |
| 能力 | 全部接口 | 178 种事件、命令、任务、持久数据等；不含网络、计分板等几组 |

插件监听实体受伤、死亡这类事件时，回调在岛线程上按实体顺序同步裁决，实体阶段仍然并行：

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/plugin-zh-dark.svg">
  <img src="assets/readme/plugin-zh-light.svg" alt="插件监听实体事件时实体阶段的耗时：不装插件 1.61 ms，原来 7.18 ms，同步裁决 1.62 ms" width="100%">
</picture>

从模板写第一个插件：[plugin-guide.md](docs/plugin-guide.md)；接口说明：[plugin-api.md](docs/plugin-api.md)；
WASM 宿主源码：[`plugins/wasm-host`](plugins/wasm-host)。

## 快速开始

需要 Rust 1.96 或更新版本。目前从源码构建：

```bash
git clone https://github.com/WJZ-P/Bamboo.git
cd Bamboo
cargo dist-server              # 正式发行配置，产物是 target/dist/bamboo
mkdir -p server && cd server
../target/dist/bamboo          # 当前目录就是服务器目录
```

第一次启动会在服务器目录写出 `server.properties`（官方的键和默认值）和 `bamboo.toml`（Bamboo 自己的项）。
想用离线账号在本机试玩，把 `online-mode` 改成 `false` 再重启，然后用 Java 版 26.3 客户端连 `127.0.0.1:25565`。
日常开发用 `cargo run --release --bin bamboo` 编得更快。

桌面控制台需要 Node.js 和 pnpm：

```bash
cd apps/desktop
pnpm install
pnpm start
```

运行参数、打包和日志见 [running.md](docs/running.md)，每一项配置见 [configuration.md](docs/configuration.md)。

## 和 Paper、Folia 比

| | Bamboo | Paper | Folia |
|---|---|---|---|
| 实现 | Rust 从零写，不含官方代码 | Java，在官方服务端上打补丁 | Paper 的分支 |
| 内存管理 | 没有 GC | JVM 垃圾回收 | JVM 垃圾回收 |
| 刻的并行 | 按岛并行，岛内实体再并行；玩家扎堆时实体仍然并行 | 一个主线程推进所有世界[¹](docs/folia.md#0-结论) | 按区域并行；玩家挤在一起只有一个区域、一个线程[²](docs/folia.md#29-已知限制和不兼容)，推荐 16 核以上[³](docs/folia.md#36-目标硬件和用户) |
| 和官方的一致性 | 85 个对拍子命令进程内比对官方代码，有意的差异逐条记录 | 有自己的改动，例如在刻之间处理数据包[⁴](docs/folia.md#31-基线vanilla-263-的-tick-v) | 改动较多：命令方块不执行、数据包函数不 tick、`/tick` 不工作、区域之间没有公共时钟[⁵](docs/folia.md#3-folia-改变了哪些-vanilla-行为-事实) |
| 插件 | 原生 C ABI 和 WASM 沙箱；**不兼容 Bukkit / Paper 插件** | Bukkit / Paper 插件，大多数公开插件面向它 | 插件要专门适配并声明支持，Paper 插件大多不能直接用[²](docs/folia.md#29-已知限制和不兼容) |
| 功能完整度 | **还不完整**：生物、战斗、数据包等还有 157 项已知缺口[⁶](docs/known-limitations.md#按归属统计) | 官方的全部功能 | 官方功能减去它禁用的部分 |
| 生态和成熟度 | 个人项目，用户和插件都很少 | 成熟，生态最大 | 面向玩家多且分散的大服 |
| 许可证 | AGPL-3.0-only | GPLv3[⁷](docs/folia.md#4-许可证) | GPLv3[⁷](docs/folia.md#4-许可证) |

Bamboo 适合想把多核用起来、又在意原版行为、愿意自己写插件的人；要现成插件生态，Paper 仍是更稳的选择。

## 文档

| 文档 | 内容 |
|---|---|
| [docs/README.md](docs/README.md) | 全部文档的索引 |
| [running.md](docs/running.md) · [configuration.md](docs/configuration.md) | 构建、运行、桌面控制台、日志；两份配置文件的每一项 |
| [features.md](docs/features.md) · [saves.md](docs/saves.md) | 逐项功能、对拍方法；存档格式和兼容边界 |
| [known-limitations.md](docs/known-limitations.md) · [coverage.md](docs/coverage.md) | 已知限制逐项核对；协议覆盖表 |
| [design.md](docs/design.md) · [architecture.md](docs/architecture.md) · [folia.md](docs/folia.md) | 服务端设计、crate 划分、Folia 调研 |
| [benchmarks.md](docs/benchmarks.md) | 和 Paper、Folia 的同机实测：方法、每轮数字、可比性限制 |
| [performance-optimizations.md](docs/performance-optimizations.md) · [profiling.md](docs/profiling.md) | 做过的优化和数字、剖析和压测工具 |
| [plugin-guide.md](docs/plugin-guide.md) · [plugin-api.md](docs/plugin-api.md) | 插件教程、接口说明 |
| [upgrading.md](docs/upgrading.md) | 升级游戏版本、重新生成数据、各对拍命令 |

## License

代码使用 [AGPL-3.0-only](LICENSE) 许可。以下内容不在 AGPL 许可范围内：

- `assets/icon.png` 是 Minecraft 的竹子贴图，版权归 Mojang 所有。
- `crates/mc-bamboo-data/src/generated/` 里的数据来自官方服务端，相关权利归 Mojang 所有。
- `apps/desktop/src/assets/fonts/` 是 [Fusion Pixel Font](https://github.com/TakWolf/fusion-pixel-font)，许可证见同目录的 `licenses/`。
- `tools/readme-charts/glyphs.json.gz` 和 `site/fonts/` 由 Fusion Pixel Font 导出，许可证同上，见各自目录的 `licenses/`。

桌面 APP 的图标（`apps/desktop/src-tauri/icons/`）不是这张贴图：它由 `apps/desktop/scripts/make-icon.mjs` 把代码里画的 16×16 竹子像素图放大生成，属于本仓库的代码。

Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.
