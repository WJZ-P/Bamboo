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

Bamboo 用 Rust 实现 Minecraft Java 26.3 服务端。远处的玩家在不同区域并行活动，聚在一起时，多个线程也能分担生物 AI 和移动计算。

[快速开始](#快速开始) · [桌面控制台](#桌面控制台) · [插件开发](#插件) · [文档索引](docs/README.md)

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
<b>对照原版验证</b><br />
用相同输入对照 Bamboo 和官方 26.3 的输出，覆盖方块更新、光照、地形生成、战利品、菜单和生物行为。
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
服务端按 CPU 核数分配线程。可在 <code>bamboo.toml</code> 调整实体并行度、生物活动距离和推挤上限。
<a href="docs/running.md#缺省是性能优先">配置说明</a>
</td>
<td width="33%" valign="top">
<img src="assets/readme/icons/plugin.svg" width="32" alt="" /><br />
<b>原生 + WASM 插件</b><br />
C ABI 1.4 开发版支持区域快照、可取消任务和背包多格原子更新，附 Rust SDK 和模板。WASM 组件插件跑在沙箱里，碰不到进程内存、文件和网络，超时或出错只换掉那个实例。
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

[打开交互压测现场](https://wjz-p.github.io/Bamboo/#performance) · [测试方法与原始记录](docs/benchmarks.md)

拖动查看 [5,000 只僵尸的围栏](https://wjz-p.github.io/Bamboo/?scene=crowd#performance)、[15×15 红石阵列](https://wjz-p.github.io/Bamboo/?scene=arrays#performance)和 [12 格直线时钟](https://wjz-p.github.io/Bamboo/?scene=clocks#performance)。切换负载和采样轮次，可对照三个服务端的 TPS、进程 CPU 和峰值 RSS。动画按实测 TPS 推进，实体动作和脉冲为示意。

Apple M4 Pro，14 核，48 GB 内存。三家依次运行，每组取 3 轮中位数。区块工作线程均为 13 条，Bamboo 岛线程和 Folia 区域线程均为 7 条。Java 堆初始 1 GB，上限 10 GB。20 TPS 是满速，每刻预算 50 毫秒。

<!-- readme-charts:vs:start -->

### 性能亮点

| 场景与指标 | Bamboo | Paper | Folia |
|---|---:|---:|---:|
| 启动到可进服（秒） | **1.48** | 6.78 | 6.06 |
| 空载 CPU（单核 %） | **1.09** | 8.27 | 4.32 |
| 空载 RSS（MiB） | **413** | 1,438 | 1,247 |
| 20 人飞行跑图 · TPS | **20.00** | 8.35 | 8.54 |
| 200 人分散 · 峰值 RSS（MiB） | **5,571** | 10,805 | 10,291 |
| 单区块 2,500 只僵尸 · TPS | **20.00** | 14.37 | 14.12 |
| 单区块 5,000 只僵尸 · TPS | **20.00** | 3.70 | 3.56 |
| 5,000 只僵尸 · 峰值 RSS（MiB） | **838** | 1,772 | 1,624 |

**单区块 5,000 只僵尸**时，Bamboo 以平均 2.29 核（整机 14 核的 16.4%）维持 20.00 TPS。AI 和移动分给多个线程，推挤按目标分组并行计算。[逐只观测](docs/benchmarks.md#5000-只时每只僵尸还在执行-ai-吗)中，每只僵尸都执行了 1,200 次全速 AI。

### 高频红石

开启缓存后，Bamboo 在 1,600 台直线时钟下的平均 CPU 占用从 0.76 核降至 0.26 核，在 128 台阵列下从 1.01 核降至 0.24 核。

**8,000 台直线时钟**同时工作时，Bamboo 开缓存以平均 **0.77 核**维持 20.00 TPS。Paper 和 Folia 开启 Alternate Current 后分别使用 2.39 核和 2.49 核。
三轮峰值 RSS 的中位数为 Bamboo **668 MiB**、Paper 1,680 MiB、Folia 1,420 MiB。

**15×15 红石阵列**每档每家测 3 轮，每轮 60 秒，逐台检查末端更新。三轮均达到 19.90 TPS 的最高实测档为 **Bamboo 2,304 台、Paper 960 台、Folia 960 台**。

| 阵列数 · TPS 中位数 | Bamboo 缓存开 | Paper Alternate Current | Folia Alternate Current |
|---:|---:|---:|---:|
| 1,024 | **20.00** | 18.55 | 18.55 |
| 1,536 | **20.00** | 12.70 | 13.16 |
| 2,048 | **20.00** | 10.04 | 10.24 |
| 2,304 | **20.00** | 8.98 | 9.03 |
| 2,560 | **19.54** | 8.02 | 8.02 |
| 3,072 | **16.33** | 6.50 | 6.53 |

[完整结果与测试条件](docs/benchmarks.md) · [阵列负载图](docs/bench/array-limits.svg) · [逐轮数据](docs/bench/array-limits.json)

<!-- readme-charts:vs:end -->

### Bamboo 自己的优化

下面每个数字都是仓库文档里记下的实测，改前和改后在同一台机器、同一时间段交替测量。

<picture>
  <source media="(max-width: 640px) and (prefers-color-scheme:dark)" srcset="assets/readme/internal-zh-narrow-dark.svg">
  <source media="(max-width: 640px)" srcset="assets/readme/internal-zh-narrow-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/internal-zh-dark.svg">
  <img src="assets/readme/internal-zh-light.svg" alt="Bamboo 自己的优化前后对比" width="100%">
</picture>

出处：
[存盘卡顿](docs/performance-optimizations.md#49-已有大存档的读写读档少扫几遍落盘少刷几次盘换-zlib-后端2026-12-04分支-perf-large-save) ·
[熔炉休眠](docs/performance-optimizations.md#7g-会动的方块实体按事件休眠400-台熔炉-748819-µs--4850-µs--刻) ·
[寻路缓存](docs/performance-optimizations.md#47-生物热路径寻路缓存推挤查询并行发布掉落物合并寻邻2026-12-04分支-perf-mobs) ·
[地表和雕刻器](docs/performance-optimizations.md#10-地表和雕刻器122-ms--17-ms--区块) ·
[抢 CPU 时跑图](docs/performance-optimizations.md#59-单人跑图的-cant-keep-up刻里的活不重是每刻要等的线程排不上2026-12-06分支-explore-lag) ·
[插件性能实测](docs/plugin-api.md#生产实现的交替测量) ·
[跑新地图](docs/performance-optimizations.md#48-新地图探索生成流水线拆开计分和逐项优化2026-12-04分支-perf-worldgen) ·
[地形缓存](docs/performance-optimizations.md#14-地形缓存改成全进程共用一份按字节封顶8-线程-rss-4882--2042-mb)。
全部优化和复现方法见 [performance-optimizations.md](docs/performance-optimizations.md)，测量工具见 [profiling.md](docs/profiling.md)。
图由 [`tools/readme-charts`](tools/readme-charts/charts.py) 从 [`docs/bench/bamboo-internal.json`](docs/bench/bamboo-internal.json) 生成。

## 架构

<picture>
  <source media="(max-width: 640px) and (prefers-color-scheme:dark)" srcset="assets/readme/architecture-zh-narrow-dark.svg">
  <source media="(max-width: 640px)" srcset="assets/readme/architecture-zh-narrow-light.svg">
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

[功能详解](docs/features.md) · [存档与迁移](docs/saves.md) · [生物活动与性能设置](docs/running.md#缺省是性能优先)

## 桌面控制台

标题栏可切换深浅配色。[查看浅色模式](assets/readme/app-light.webp) · [Linux 无桌面服务器的 Web 面板](docs/running.md#web-panel)

[下载 Windows x64 便携版](https://github.com/WJZ-P/Bamboo/releases/download/v0.1.0-beta.2/bamboo-windows-x86_64.zip) · [开服和旧存档迁移](tools/windows/README.md)。完整解压后双击根目录的 `Bamboo.exe`。世界、设置、插件、日志和备份默认随包保存，停服退出后复制整个文件夹即可换盘或换电脑。

用 `bamboo-panel` 启动服务端后，可以通过 SSH 隧道在浏览器管理启停、日志、玩家、世界、备份、插件和配置。[Linux x86_64 安装与打包](tools/linux/README.md) · [Linux 构建](https://github.com/WJZ-P/Bamboo/actions/workflows/linux.yml)

便携版三个入口默认共用根目录的 `plugins/`。自选插件目录请放在便携目录内，路径按相对位置保存。旧版用户请先[迁移世界和插件](tools/windows/README.md#换盘和换电脑)。

<img src="assets/readme/app-overview.webp" alt="桌面控制台总览页：像素风的方块世界背景、启停按钮、在线玩家、CPU 和内存、最近大事" width="100%" />

<table>
<tr>
<td width="50%"><img src="assets/readme/app-players.webp" alt="玩家页：每个在线玩家的血量、延迟和位置" /></td>
<td width="50%"><img src="assets/readme/app-world.webp" alt="世界页：标着玩家的地图，时间、天气和难度" /></td>
</tr>
<tr>
<td align="center">玩家：血量、延迟、位置，点开看背包和管理</td>
<td align="center">世界：地图、时间天气、规则、备份</td>
</tr>
<tr>
<td width="50%"><img src="assets/readme/app-console.webp" alt="控制台页：CPU、内存曲线、日志和命令输入" /></td>
<td width="50%"><img src="assets/readme/app-settings.webp" alt="设置页：官方设置和 Bamboo 优化设置" /></td>
</tr>
<tr>
<td align="center">控制台：曲线、日志、命令结果</td>
<td align="center">设置：每项写明用途和默认值</td>
</tr>
</table>

截图来自浏览器预览，数据由开发用的假后端生成（`pnpm dev`，见 [running.md](docs/running.md)）。
贴图、图标、字标和头像都是代码里画的，没有用游戏素材。

## 插件

[浏览插件目录](https://wjz-p.github.io/Bamboo/catalog.html) · [提交社区插件](plugins/README.md)

仓库自带五个可选的 Rust 原生插件：

| 插件 | 可以做什么 | 试一试 |
|---|---|---|
| [Bamboo Lands](plugins/bamboo-lands/README.md) | 圈地保护建筑，授权朋友一起施工 | `/res`、`/res info` |
| [Bamboo Essentials](plugins/bamboo-essentials/README.md) | 设置多个家、原路返回、征得同意后拜访玩家 | `/sethome 矿洞`、`/tpa Alex` |
| [Bamboo Welcome](plugins/bamboo-welcome/README.md) | 私发新人提示、重看入门指引、分页读服规 | `/welcome first`、`/rules` |
| [Bamboo Menus](plugins/bamboo-menus/README.md) | 箱子物品菜单、原版对话框、左右键、子菜单和权限 | `/menu`、`/menu shortcuts` |
| [Wasm Host](docs/plugin-guide.md#装上宿主) | 让服务器能装 `.wasm` 组件插件 | 把 `.wasm` 放进 `plugins/wasm_host/plugins/` |

它们在[发布包](https://github.com/WJZ-P/Bamboo/releases)的 `optional-plugins/` 里，把需要的插件 ZIP 原样放入[插件目录](docs/plugin-guide.md#安装到服务端)，重启后生效。也可用 Python 3.11+ 在仓库根目录运行 `python3 tools/package-plugins.py`，从 `target/plugin-packages/` 取本机版本。

[接口速查](https://wjz-p.github.io/Bamboo/docs/plugin-reference.html) · [导出插件 SDK 源码包](docs/plugin-guide.md#导出源码开发包) · [事件速查](https://wjz-p.github.io/Bamboo/plugins.html)

[WASM 接口示例](https://wjz-p.github.io/Bamboo/docs/plugin-reference.html?sdk=wasm) · [WASM 事件注册](https://wjz-p.github.io/Bamboo/plugins.html?sdk=wasm) · [组件开发与重编译](docs/plugin-guide.md#写一个-wasm-组件插件)

[巡逻与返航](docs/plugin-api-1.3.md#导航与行为) · [时间、边界与可见性](docs/plugin-api-1.3.md#世界与观察者) · [插件通信](docs/plugin-api-1.3.md#跨插件服务协议) · [经济账本](docs/plugin-api-1.3.md#经济账本)

原生和 WASM 插件可以同时运行。原生 SDK 有 349 个宿主接口和 217 种事件，其中 346 个接口和全部事件 WASM 也能用。原生插件直接加载，适合高频事件。安装可选的 [`wasm_host`](docs/plugin-guide.md#装上宿主) 后，同一份 WASM 组件可以跨平台分发。Bamboo 使用自己的插件接口，Bukkit 和 Paper 插件需要适配。

| | 原生插件 | WASM 组件插件 |
|---|---|---|
| 接口 | [C ABI 1.4（开发版）](docs/plugin-reference.md)，[头文件](crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h) | WIT 包 `bamboo:plugin@1.4.0`，由 C ABI 生成 |
| 开发工具 | [Rust SDK](crates/bamboo-plugin)、[模板](tools/plugin-template)、[测试工具](crates/bamboo-plugin-test) | [Rust SDK](plugins/wasm-host/sdk)、[C 示例](plugins/wasm-host/examples/c)、[WIT 定义](plugins/wasm-host/wit/1.4.0/plugin.wit) |
| 分发 | 每个平台一份动态库 | 一份 `.wasm` 到处用 |
| 隔离 | 和服务端同一进程 | 沙箱：碰不到进程内存、文件和网络；回调 5 ms CPU 预算，超时或 trap 换一个新实例，反复出错才停用这一个 |
| 宿主接口 | 349 个，含生物寻路、自定义 AI、世界控制、可见性、服务与经济账本，1.4 加了 125 个 | 346 个，另有补全、网络回复和自己的数据八个辅助导入 |
| 事件 | 217 种，1.4 加了 12 种 | 217 种，含登录、服务器列表、插件消息、窗口、区域和状态变化 |

在牛群测试中，插件监听受伤和死亡时，每刻更新牛群的耗时从 7.18 毫秒降到 1.62 毫秒，和不装插件时的 1.61 毫秒接近：

<picture>
  <source media="(max-width: 640px) and (prefers-color-scheme:dark)" srcset="assets/readme/plugin-zh-narrow-dark.svg">
  <source media="(max-width: 640px)" srcset="assets/readme/plugin-zh-narrow-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/plugin-zh-dark.svg">
  <img src="assets/readme/plugin-zh-light.svg" alt="每刻更新牛群的耗时：不装插件 1.61 毫秒，监听受伤和死亡时优化前 7.18 毫秒，优化后 1.62 毫秒" width="100%">
</picture>

从模板写第一个插件：[plugin-guide.md](docs/plugin-guide.md)；接口说明：[plugin-api.md](docs/plugin-api.md)；
WASM 宿主源码：[`plugins/wasm-host`](plugins/wasm-host)。

## 快速开始

拿到 Linux x86_64 包后可按[安装说明](tools/linux/README.md)直接安装。自己编译需要 Rust 1.96 或更新版本：

```bash
git clone https://github.com/WJZ-P/Bamboo.git
cd Bamboo
cargo dist-server              # 正式发行配置，产物是 target/dist/bamboo
mkdir -p server && cd server
../target/dist/bamboo          # 当前目录就是服务器目录
```

第一次启动会在服务器目录写出 `server.properties` 和 `bamboo.toml`。用 Java 版 26.3 客户端连接 `127.0.0.1:25565`。
仅在本机离线试玩时，可在 `server.properties` 同时设置 `server-ip=127.0.0.1` 和 `online-mode=false` 后重启。使用已有世界前，建议先备份并阅读[存档说明](docs/saves.md)。
日常开发用 `cargo run --release --bin bamboo` 编得更快。

桌面控制台需要 Node.js 和 pnpm。另开终端，在仓库根目录运行以下命令。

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
| 插件 | 原生 C ABI、WASM 组件 | Bukkit / Paper 插件 | 需要适配 Folia 区域调度的插件 |
| 许可证 | AGPL-3.0-only | GPLv3[⁴](docs/folia.md#4-许可证) | GPLv3[⁴](docs/folia.md#4-许可证) |

[多区域调度与线程模型](docs/folia.md) · [插件开发指南](docs/plugin-guide.md)

## 文档

| 文档 | 内容 |
|---|---|
| [docs/README.md](docs/README.md) | 全部文档的索引 |
| [running.md](docs/running.md) · [configuration.md](docs/configuration.md) | 构建、运行、桌面控制台、日志；两份配置文件的每一项 |
| [features.md](docs/features.md) · [saves.md](docs/saves.md) | 逐项功能、对拍方法；存档格式和兼容边界 |
| [design.md](docs/design.md) · [architecture.md](docs/architecture.md) · [folia.md](docs/folia.md) | 服务端设计、crate 划分、Folia 调研 |
| [benchmarks.md](docs/benchmarks.md) | 和 Paper、Folia 的同机实测：方法、每轮数字、可比性限制 |
| [performance-optimizations.md](docs/performance-optimizations.md) · [profiling.md](docs/profiling.md) | 做过的优化和数字、剖析和压测工具 |
| [plugin-guide.md](docs/plugin-guide.md) · [plugin-api.md](docs/plugin-api.md) | 插件教程、接口说明 |
| [upgrading.md](docs/upgrading.md) | 升级游戏版本、重新生成数据、各对拍命令 |

## License

代码使用 [AGPL-3.0-only](LICENSE) 许可。以下内容不在 AGPL 许可范围内：

- 早期的 32×32 单支竹子标志参考了 Minecraft 的竹子物品贴图，原贴图版权归 Mojang 所有。
- 网页压测演示的角色、方块和物品贴图数据（`tools/pages/textures.generated.json`）来自 Minecraft Java 26.3 客户端，原贴图版权归 Mojang 所有。
- `crates/mc-bamboo-data/src/generated/` 里的数据来自官方服务端，相关权利归 Mojang 所有。
- `apps/desktop/src/assets/fonts/` 是 [Fusion Pixel Font](https://github.com/TakWolf/fusion-pixel-font)，许可证见同目录的 `licenses/`。
- `tools/readme-charts/glyphs.json.gz` 和 `site/fonts/` 由 Fusion Pixel Font 导出，许可证同上，见各自目录的 `licenses/`。

桌面端、网站和 README 共用一张 [16×16 的金节竹像素图](apps/desktop/src/art/pixels.ts)。修改 `ITEMS.bamboo` 后，运行 `node apps/desktop/scripts/make-icon.mjs` 生成各尺寸应用图标，运行 `python3 tools/readme-charts/charts.py` 更新网站和 README 的 SVG。

Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.
