<div align="center">

<img src="assets/readme/logo.svg" width="96" alt="" />

<img src="assets/readme/wordmark.svg" width="480" alt="BAMBOO" />

**A Minecraft Java 26.3 server written from scratch in Rust**

Island-parallel ticking · bit-for-bit checks against vanilla code · native and WASM plugins · a pixel-art desktop console

<img src="assets/readme/badges/minecraft.svg" alt="Minecraft Java 26.3" />
<img src="assets/readme/badges/protocol.svg" alt="protocol 777" />
<img src="assets/readme/badges/rust.svg" alt="Rust 1.96+" />
<img src="assets/readme/badges/license.svg" alt="license AGPL-3.0" />
<img src="assets/readme/badges/tests.svg" alt="tests" />
<img src="assets/readme/badges/oracles.svg" alt="vanilla oracles" />

[中文](README.md) · English · [Website](https://wjz-p.github.io/Bamboo/)

</div>

Bamboo is a personal open-source project. It contains no vanilla code: the protocol, chunks, mob AI
and world generation are all rewritten in Rust, aiming to behave like the official 26.3 server while
putting every core to work. It is still in development; every gap is listed in the
[known limitations](docs/known-limitations.md). Most documentation is in Chinese.

## Highlights

<table>
<tr>
<td width="33%" valign="top">
<img src="assets/readme/icons/relay.svg" width="32" alt="" /><br />
<b>Island parallelism</b><br />
Far-apart players form separate islands that island threads advance in parallel; entities inside an island run in parallel batches, 4.0× faster on 8 threads in a 3,000-item stress scene.
<a href="docs/design.md">Design</a> · <a href="docs/performance-optimizations.md#5-实体并行驱动8-线程从快-18-倍到快-40-倍">Numbers</a>
</td>
<td width="33%" valign="top">
<img src="assets/readme/icons/gem.svg" width="32" alt="" /><br />
<b>Checked against vanilla</b><br />
85 oracle subcommands run the official 26.3 code in-process to pose cases and compare answers: blocks, light, world generation, loot, menus, mob state tick by tick… and the full verification runs <code>cargo test</code> with 7,700+ tests, all passing.
<a href="docs/upgrading.md">Oracle tools</a> · <a href="docs/bench/project-stats.json">How it's counted</a>
</td>
<td width="33%" valign="top">
<img src="assets/readme/icons/shield.svg" width="32" alt="" /><br />
<b>Memory-safe, no GC</b><br />
Written in Rust, with no garbage-collection pauses. Every piece of mutable state has exactly one owner at a time, enforced by ownership at compile time instead of runtime checks.
<a href="docs/folia.md#0-结论">Why</a>
</td>
</tr>
<tr>
<td width="33%" valign="top">
<img src="assets/readme/icons/bolt.svg" width="32" alt="" /><br />
<b>Fast by default</b><br />
Distant mobs think less often, entity pushing is capped at 8, chunk generation threads follow the core count. Set an item to 0 or 1 in <code>bamboo.toml</code> to get vanilla behaviour back.
<a href="docs/running.md#缺省是性能优先">Trade-offs</a>
</td>
<td width="33%" valign="top">
<img src="assets/readme/icons/plugin.svg" width="32" alt="" /><br />
<b>Native + WASM plugins</b><br />
A frozen C ABI 1.2 with a Rust SDK and template. WASM component plugins run in a sandbox with no access to process memory, files or network; a timeout or error disables only that plugin.
<a href="docs/plugin-guide.md">Plugin guide</a>
</td>
<td width="33%" valign="top">
<img src="assets/readme/icons/terminal.svg" width="32" alt="" /><br />
<b>Pixel-art desktop console</b><br />
Start and stop, live CPU and memory, logs and commands, players, plugins and settings in one window, over a block world rendered live with WebGL2.
<a href="#desktop-console">Screenshots</a>
</td>
</tr>
</table>

## Performance

### Same machine as Paper and Folia

Measured one after another on an Apple M4 Pro (14 cores: 10 performance + 4 efficiency), 48 GB, macOS 27.2. All three run out of the box, each scenario 3 times, medians shown; the bots run on the same machine. Method, the raw numbers of every run and all comparability limits: [docs/benchmarks.md](docs/benchmarks.md).

- **Cold start in 1.6 s** until joinable, against 6.8 / 6.7 s for Paper / Folia, whose time includes JVM startup and pre-touching a 10 GB heap. Idle CPU: Bamboo 0.86% of one core, Paper 6.2%, Folia 3.3%.
- **100 and 200 players spread out, defaults**: at 100 Bamboo and Folia hold 20 TPS, Paper 14.5; at 200 Bamboo 19.52, Folia 9.69, Paper 2.35. Out of the box Folia gets 1 tick thread on this machine; given the same 7 threads as Bamboo's islands it reaches 20.00 TPS with a better command p99 than Bamboo (52 vs 191 ms, 1 run). Paper stays at 2.3 with more threads.
- **Exploring, defaults**: 20 players flying straight, Bamboo delivers 573 chunks/s, Paper / Folia 82 / 80. Most of that lead comes from default thread counts: Paper / Folia start 3 chunk workers, Bamboo 13 (one per core but one). With 13 workers they deliver 755 / 772 chunks/s, more than Bamboo, but their TPS falls to 8.3 / 8.4 (1 run).
- **Not always less CPU**: with 1000 and 3000 farm animals Bamboo uses 10–15% more CPU than Paper / Folia, and the most with 50 players spread out. Commands wait for the tick boundary, so with few players their round trip is about a tick slower than Paper's. Bamboo also implements less of vanilla than Paper, and what is missing costs no CPU.
- **Memory does not compare directly**: following the Paper docs, Paper / Folia run a fixed 10 GB heap pre-touched at startup (`-Xms10G -Xmx10G`), so their footprint sits near 11 GB by setting, not by need. Heap left after GC: about 6.1 GB at 200 players (Bamboo's footprint 5.1 GB), 0.4–0.5 GB with the animals (close to Bamboo's).

<!-- readme-charts:vs:start -->

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-overview-en-dark.svg">
  <img src="assets/readme/vs-overview-en-light.svg" alt="Bamboo vs Paper and Folia: ratio per metric" width="100%">
</picture>

<details>
<summary>Medians of every metric (main results and thread-matched runs)</summary>

Main results: all three out of the box, median of 3 runs per scenario.

| Scenario | Metric | Bamboo | Paper | Folia |
|---|---|---:|---:|---:|
| Startup and idle | Cold start to joinable (s ↓) | **1.60** | 6.77 | 6.74 |
| Startup and idle | Memory when joinable (physical footprint) (MiB ↓) | 283 | 11,054 | 10,882 |
| Startup and idle | Idle CPU over 60 s (% of one core ↓) | **0.86** | 6.23 | 3.34 |
| Startup and idle | Memory after 60 s idle (physical footprint) (MiB ↓) | 227 | 11,059 | 10,886 |
| Startup and idle | CPU 70–130 s after emptying (only Bamboo pauses ticking out of the box) (% of one core ↓) | **0.08** | 3.87 | 0.58 |
| 20 players exploring by air | Chunks delivered per second (chunk/s ↑) | **573** | 81.8 | 80.4 |
| 20 players exploring by air | Share of time stuck waiting for chunks (% ↓) | **0.06** | 27.9 | 24.6 |
| 20 players exploring by air | Chunks delivered per second per core (chunk/s ↑) | **62.7** | 22.8 | 22.6 |
| 20 players exploring by air | TPS (as players see it) (tick/s ↑) | 20.0 | 20.0 | 20.0 |
| 20 players exploring by air | Server CPU (% of one core ↓) | 913 | 360 | **356** |
| 20 players exploring by air | Memory (physical footprint, window peak) (MiB ↓) | 3,606 | 11,190 | 10,968 |
| 50 players spread out | TPS (as players see it) (tick/s ↑) | 20.0 | 20.0 | 20.0 |
| 50 players spread out | Server CPU (% of one core ↓) | 92.8 | 84.1 | **78.7** |
| 50 players spread out | Memory (physical footprint, window peak) (MiB ↓) | 1,583 | 11,251 | 11,016 |
| 50 players spread out | TPS seen by the slowest bot (tick/s ↑) | 20.0 | 20.0 | 20.0 |
| 50 players spread out | Network round trip p99 (ping/pong) (ms ↓) | 0.73 | 2.07 | **0.32** |
| 50 players spread out | Command round trip p99 (via tick thread) (ms ↓) | 65.2 | **23.3** | 50.6 |
| 100 players spread out | TPS (as players see it) (tick/s ↑) | **20.0** | 14.5 | **20.0** |
| 100 players spread out | Server CPU (% of one core ↓) | 135 | 146 | **134** |
| 100 players spread out | Memory (physical footprint, window peak) (MiB ↓) | 2,656 | 11,278 | 11,042 |
| 100 players spread out | TPS seen by the slowest bot (tick/s ↑) | **20.0** | 14.4 | **20.0** |
| 100 players spread out | Network round trip p99 (ping/pong) (ms ↓) | 0.61 | 3.59 | **0.55** |
| 100 players spread out | Command round trip p99 (via tick thread) (ms ↓) | 80.9 | 80.3 | **52.4** |
| 200 players spread out | TPS (as players see it) (tick/s ↑) | **19.5** | 2.35 | 9.69 |
| 200 players spread out | Server CPU (% of one core ↓) | 282 | **165** | 167 |
| 200 players spread out | Memory (physical footprint, window peak) (MiB ↓) | 5,133 | 11,347 | 11,093 |
| 200 players spread out | TPS seen by the slowest bot (tick/s ↑) | **19.5** | 2.35 | 9.65 |
| 200 players spread out | Network round trip p99 (ping/pong) (ms ↓) | **1.39** | 9.17 | 1.71 |
| 200 players spread out | Command round trip p99 (via tick thread) (ms ↓) | 191 | 598 | **114** |
| 1000 farm animals near spawn | TPS (as players see it) (tick/s ↑) | 20.0 | 20.0 | 20.0 |
| 1000 farm animals near spawn | Server CPU (% of one core ↓) | 31.2 | 28.3 | **27.2** |
| 1000 farm animals near spawn | Memory (physical footprint, window peak) (MiB ↓) | 415 | 11,141 | 10,931 |
| 1000 farm animals near spawn | Command round trip p99 (via tick thread) (ms ↓) | 54.9 | **7.51** | 43.1 |
| 3000 farm animals near spawn | TPS (as players see it) (tick/s ↑) | 20.0 | 20.0 | 20.0 |
| 3000 farm animals near spawn | Server CPU (% of one core ↓) | 53.6 | **47.6** | 48.7 |
| 3000 farm animals near spawn | Memory (physical footprint, window peak) (MiB ↓) | 464 | 11,135 | 10,934 |
| 3000 farm animals near spawn | Command round trip p99 (via tick thread) (ms ↓) | 59.8 | **0.35** | 40.7 |

Paper / Folia run a fixed 10 GB Java heap pre-touched at startup (-Xms10G -Xmx10G, AlwaysPreTouch); most of their footprint is that setting, not what they need. Heap left after GC: see [docs/benchmarks.md](docs/benchmarks.md).

Supplementary: Paper / Folia with Bamboo's thread counts, 1 run only; the Bamboo column is the same scenario from the main results.

| Scenario | Metric | Bamboo | Paper | Folia |
|---|---|---:|---:|---:|
| 20 players exploring by air (Paper / Folia threads matched to Bamboo) | Chunks delivered per second (chunk/s ↑) | 573 | 755 | **772** |
| 20 players exploring by air (Paper / Folia threads matched to Bamboo) | Share of time stuck waiting for chunks (% ↓) | 0.06 | **0.00** | **0.00** |
| 20 players exploring by air (Paper / Folia threads matched to Bamboo) | Chunks delivered per second per core (chunk/s ↑) | 62.7 | 69.3 | **71.2** |
| 20 players exploring by air (Paper / Folia threads matched to Bamboo) | TPS (as players see it) (tick/s ↑) | **20.0** | 8.28 | 8.43 |
| 20 players exploring by air (Paper / Folia threads matched to Bamboo) | Server CPU (% of one core ↓) | **913** | 1,090 | 1,085 |
| 20 players exploring by air (Paper / Folia threads matched to Bamboo) | Memory (physical footprint, window peak) (MiB ↓) | 3,606 | 11,232 | 10,993 |
| 200 players spread out (Paper / Folia threads matched to Bamboo) | TPS (as players see it) (tick/s ↑) | 19.5 | 2.29 | **20.0** |
| 200 players spread out (Paper / Folia threads matched to Bamboo) | Server CPU (% of one core ↓) | 282 | **163** | 311 |
| 200 players spread out (Paper / Folia threads matched to Bamboo) | Memory (physical footprint, window peak) (MiB ↓) | 5,133 | 11,367 | 11,115 |
| 200 players spread out (Paper / Folia threads matched to Bamboo) | TPS seen by the slowest bot (tick/s ↑) | 19.5 | 2.29 | **20.0** |
| 200 players spread out (Paper / Folia threads matched to Bamboo) | Network round trip p99 (ping/pong) (ms ↓) | **1.39** | 12.6 | 1.86 |
| 200 players spread out (Paper / Folia threads matched to Bamboo) | Command round trip p99 (via tick thread) (ms ↓) | 191 | 568 | **52.2** |

</details>

<details>
<summary>Detailed chart per scenario</summary>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-startup-idle-en-dark.svg">
  <img src="assets/readme/vs-startup-idle-en-light.svg" alt="Startup and idle" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-explore-20-en-dark.svg">
  <img src="assets/readme/vs-explore-20-en-light.svg" alt="20 players exploring by air" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-spread-50-en-dark.svg">
  <img src="assets/readme/vs-spread-50-en-light.svg" alt="50 players spread out" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-spread-100-en-dark.svg">
  <img src="assets/readme/vs-spread-100-en-light.svg" alt="100 players spread out" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-spread-200-en-dark.svg">
  <img src="assets/readme/vs-spread-200-en-light.svg" alt="200 players spread out" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-entities-1000-en-dark.svg">
  <img src="assets/readme/vs-entities-1000-en-light.svg" alt="1000 farm animals near spawn" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-entities-3000-en-dark.svg">
  <img src="assets/readme/vs-entities-3000-en-light.svg" alt="3000 farm animals near spawn" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-explore-20-matched-threads-en-dark.svg">
  <img src="assets/readme/vs-explore-20-matched-threads-en-light.svg" alt="20 players exploring by air (Paper / Folia threads matched to Bamboo)" width="100%">
</picture>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/vs-spread-200-matched-threads-en-dark.svg">
  <img src="assets/readme/vs-spread-200-matched-threads-en-light.svg" alt="200 players spread out (Paper / Folia threads matched to Bamboo)" width="100%">
</picture>

</details>

<!-- readme-charts:vs:end -->

### Bamboo's own optimizations

Every number below is a measurement written down in the repository's docs, before and after measured alternately on the same machine in the same time window.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/internal-en-dark.svg">
  <img src="assets/readme/internal-en-light.svg" alt="Before and after Bamboo's own optimizations" width="100%">
</picture>

Sources:
[save stall](docs/performance-optimizations.md#49-已有大存档的读写读档少扫几遍落盘少刷几次盘换-zlib-后端2026-12-04分支-perf-large-save) ·
[sleeping furnaces](docs/performance-optimizations.md#7g-会动的方块实体按事件休眠400-台熔炉-748819-µs--4850-µs--刻) ·
[path cache](docs/performance-optimizations.md#47-生物热路径寻路缓存推挤查询并行发布掉落物合并寻邻2026-12-04分支-perf-mobs) ·
[surface and carvers](docs/performance-optimizations.md#10-地表和雕刻器122-ms--17-ms--区块) ·
[exploring on a busy CPU](docs/performance-optimizations.md#59-单人跑图的-cant-keep-up刻里的活不重是每刻要等的线程排不上2026-12-06分支-explore-lag) ·
[plugin verdicts](docs/plugin-api.md#生产实现的交替测量) ·
[new terrain](docs/performance-optimizations.md#48-新地图探索生成流水线拆开计分和逐项优化2026-12-04分支-perf-worldgen) ·
[terrain cache](docs/performance-optimizations.md#14-地形缓存改成全进程共用一份按字节封顶8-线程-rss-4882--2042-mb).
All optimizations and how to reproduce them: [performance-optimizations.md](docs/performance-optimizations.md); measurement tools: [profiling.md](docs/profiling.md).
The chart is generated by [`tools/readme-charts`](tools/readme-charts/charts.py) from [`docs/bench/bamboo-internal.json`](docs/bench/bamboo-internal.json).

## Architecture

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/architecture-en-dark.svg">
  <img src="assets/readme/architecture-en-light.svg" alt="Bamboo's threads: connections, master, islands, Director, compute pool and file thread" width="100%">
</picture>

- **Connection tasks** run on tokio and only handle protocol, codecs and keep-alive; they never touch world state.
- **The master** owns global state, dispatches islands to island threads each tick and takes them back at the deadline. By default there are half as many island threads as logical cores, clamped to 2–8.
- **An island** owns the blocks, players, entities, light and randomness of its chunks; anything across islands goes by message, never by shared mutable state.
- **A Director** per dimension runs chunk tickets and the load pipeline; generation, parsing and encoding go to the compute pool, disk I/O to the file thread.

Details: [design.md](docs/design.md), [multi-region ticking](docs/multi-region-tick-design.md), [island plan](docs/island-implementation-plan.md);
how it differs from Folia: [folia.md](docs/folia.md); crate layout: [architecture.md](docs/architecture.md).

## What works

- **Three dimensions**: overworld, nether and end; new worlds use `normal` noise terrain with structures, `level-type=flat` for superflat.
- **Survival**: building, gathering, crafting, trading, advancements; chests, pistons, signs, books and lecterns; picking up and dropping items.
- **Mobs**: ported one by one from the vanilla AI and checked tick by tick, from cows and sheep to villager brains, schedules and trades, raids, the warden, the wither and the ender dragon.
- **Redstone**: wire, pistons, hoppers, command blocks, with a trigger-level cache for hot circuits.
- **Commands and datapacks**: a Brigadier-style command tree and selectors, `/execute`, datapacks, functions and `/reload`.
- **Saves**: the official 26.3 Anvil layout; the crash test ends by reading the whole world directory back with the vanilla codecs.
- **Networking**: online-mode authentication and encryption, BungeeCord / Velocity forwarding, resource packs, GameSpy4 query.
- **Operations**: log archiving, crash reports, two config files (`server.properties` as in vanilla, `bamboo.toml` for Bamboo's own options).

Feature by feature: [features.md](docs/features.md); saves: [saves.md](docs/saves.md); what is still missing: [known-limitations.md](docs/known-limitations.md).

## Desktop console

<img src="assets/readme/app-overview.webp" alt="Desktop console overview: a pixel-art block world, start and stop, players online, uptime, CPU and memory" width="100%" />

<table>
<tr>
<td width="50%"><img src="assets/readme/app-console.webp" alt="Console page: CPU and memory charts, logs and a command line" /></td>
<td width="50%"><img src="assets/readme/app-settings.webp" alt="Settings page: vanilla settings and Bamboo's own options" /></td>
</tr>
<tr>
<td align="center">Console: charts, logs, commands</td>
<td align="center">Settings: purpose and default of every item</td>
</tr>
</table>

Screenshots come from the browser preview with the development mock backend (`pnpm dev`, see [running.md](docs/running.md)).
The UI is in Chinese. Textures, icons, the wordmark and avatars are all drawn in code; no game assets are used.

## Plugins

| | Native plugins | WASM component plugins |
|---|---|---|
| Interface | C ABI 1.2 (frozen), [header](crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h) | WIT package `bamboo:plugin@1.2.0`, generated from the C ABI |
| Languages | Rust SDK and [template](tools/plugin-template), or anything that exports C functions | Rust, C and others that compile to `wasm32-wasip2` components |
| Shipping | One dynamic library per platform | One `.wasm` everywhere |
| Isolation | Same process as the server | Sandbox: no process memory, files or network; 5 ms CPU budget per callback, a timeout or trap disables only that guest |
| Reach | The full API | 178 events, commands, tasks, persistent data and more; not networking, scoreboards and a few other groups |

When a plugin listens to entity events such as hurt and death, its callbacks run on the island thread in entity order as synchronous verdicts, and the entity phase stays parallel:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/plugin-en-dark.svg">
  <img src="assets/readme/plugin-en-light.svg" alt="Entity phase time with a plugin listening to entity events: 1.61 ms without plugins, 7.18 ms before, 1.62 ms with synchronous verdicts" width="100%">
</picture>

First plugin from the template: [plugin-guide.md](docs/plugin-guide.md); API reference: [plugin-api.md](docs/plugin-api.md);
WASM host sources: [`plugins/wasm-host`](plugins/wasm-host).

## Quick start

Requires Rust 1.96 or newer. Build from source:

```bash
git clone https://github.com/WJZ-P/Bamboo.git
cd Bamboo
cargo dist-server              # release profile for distribution; output target/dist/bamboo
mkdir -p server && cd server
../target/dist/bamboo          # the current directory is the server directory
```

The first start writes `server.properties` (vanilla keys and defaults) and `bamboo.toml` (Bamboo's own options) into the server directory.
To try it locally with an offline account, set `online-mode` to `false`, restart, and connect a Java Edition 26.3 client to `127.0.0.1:25565`.
For everyday development, `cargo run --release --bin bamboo` builds faster.

The desktop console needs Node.js and pnpm:

```bash
cd apps/desktop
pnpm install
pnpm start
```

Running, packaging and logs: [running.md](docs/running.md); every config item: [configuration.md](docs/configuration.md).

## Compared with Paper and Folia

| | Bamboo | Paper | Folia |
|---|---|---|---|
| Implementation | Rust from scratch, no vanilla code | Java, patches on the vanilla server | A fork of Paper |
| Memory management | No GC | JVM garbage collection | JVM garbage collection |
| Parallel ticking | Islands in parallel, entities in parallel inside; entities stay parallel when players crowd together | One main thread ticks every world[¹](docs/folia.md#0-结论) | Regions in parallel; players crowded together are one region on one thread[²](docs/folia.md#29-已知限制和不兼容); 16+ cores recommended[³](docs/folia.md#36-目标硬件和用户) |
| Agreement with vanilla | 85 oracle subcommands compare against vanilla code in-process; deliberate differences are listed one by one | Has its own changes, such as handling packets between ticks[⁴](docs/folia.md#31-基线vanilla-263-的-tick-v) | Changes more: command blocks do nothing, datapack functions don't tick, `/tick` doesn't work, regions share no clock[⁵](docs/folia.md#3-folia-改变了哪些-vanilla-行为-事实) |
| Plugins | Native C ABI and WASM sandbox; **not compatible with Bukkit / Paper plugins** | Bukkit / Paper plugins, which most public plugins target | Plugins must be adapted and declare support; most Paper plugins don't work as is[²](docs/folia.md#29-已知限制和不兼容) |
| Completeness | **Not complete**: 157 known gaps remain in mobs, combat, datapacks and more[⁶](docs/known-limitations.md#按归属统计) | All vanilla features | Vanilla minus what it disables |
| Ecosystem and maturity | A personal project with few users and plugins | Mature, the largest ecosystem | For large servers with many spread-out players |
| License | AGPL-3.0-only | GPLv3[⁷](docs/folia.md#4-许可证) | GPLv3[⁷](docs/folia.md#4-许可证) |

Bamboo suits people who want to use many cores, care about vanilla behaviour and are willing to write their own plugins; for a ready-made plugin ecosystem, Paper remains the safer choice.

## Documentation

| Document | Contents |
|---|---|
| [docs/README.md](docs/README.md) | Index of all documents |
| [running.md](docs/running.md) · [configuration.md](docs/configuration.md) | Building, running, the desktop console, logs; every item of both config files |
| [features.md](docs/features.md) · [saves.md](docs/saves.md) | Feature by feature with how each is checked; save format and compatibility |
| [known-limitations.md](docs/known-limitations.md) · [coverage.md](docs/coverage.md) | Known limitations item by item; protocol coverage |
| [design.md](docs/design.md) · [architecture.md](docs/architecture.md) · [folia.md](docs/folia.md) | Server design, crate layout, the Folia study |
| [benchmarks.md](docs/benchmarks.md) | Same-machine runs against Paper and Folia: method, every run, comparability limits |
| [performance-optimizations.md](docs/performance-optimizations.md) · [profiling.md](docs/profiling.md) | Optimizations with numbers; profiler and load tools |
| [plugin-guide.md](docs/plugin-guide.md) · [plugin-api.md](docs/plugin-api.md) | Plugin tutorial and API reference |
| [upgrading.md](docs/upgrading.md) | Upgrading the game version, regenerating data, every oracle command |

## License

The code is licensed under [AGPL-3.0-only](LICENSE). Not covered by the AGPL:

- `assets/icon.png` is Minecraft's bamboo texture, © Mojang.
- The data in `crates/mc-bamboo-data/src/generated/` comes from the official server; the related rights belong to Mojang.
- `apps/desktop/src/assets/fonts/` is [Fusion Pixel Font](https://github.com/TakWolf/fusion-pixel-font); licenses are in `licenses/` next to it.
- `tools/readme-charts/glyphs.json.gz` and `site/fonts/` are exported from Fusion Pixel Font under the same licenses, see `licenses/` in each directory.

The desktop app icons (`apps/desktop/src-tauri/icons/`) are not that texture: `apps/desktop/scripts/make-icon.mjs` scales up a 16×16 bamboo pixel mark drawn in code, so they are part of this repository's code.

Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.
