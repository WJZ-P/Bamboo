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
The C ABI 1.3 preview adds local snapshots, cancellable tasks and atomic inventory edits, with a Rust SDK and template. WASM component plugins run in a sandbox with no access to process memory, files or network; a timeout or error disables only that plugin.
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

Apple M4 Pro with 14 cores and 48 GB RAM. Servers ran one at a time, with medians over three runs. All three used 13 chunk workers. Bamboo and Folia used seven region threads each. The Java heap started at 1 GB with a 10 GB cap. Full speed is 20 TPS, or 50 ms per tick.

<!-- readme-charts:vs:start -->

### Performance highlights

| Workload and metric | Bamboo | Paper | Folia |
|---|---:|---:|---:|
| Cold start to join (s) | **1.48** | 6.78 | 6.06 |
| Idle CPU (% of one core) | **1.09** | 8.27 | 4.32 |
| Idle RSS (MiB) | **413** | 1,438 | 1,247 |
| 20 flying players · TPS | **20.00** | 8.35 | 8.54 |
| 200 spread-out players · peak RSS (MiB) | **5,571** | 10,805 | 10,291 |
| 2,500 zombies in one chunk · TPS | **20.00** | 14.37 | 14.12 |
| 5,000 zombies in one chunk · TPS | **20.00** | 3.70 | 3.56 |
| 5,000 zombies · peak RSS (MiB) | **838** | 1,772 | 1,624 |

With **5,000 zombies in one chunk**, Bamboo sustained 20.00 TPS on an average of 2.29 cores (16.4% of 14 cores). AI and movement run across multiple threads, with pushes grouped by target. In the [activity probe](docs/benchmarks.md#5000-只时每只僵尸还在执行-ai-吗), every zombie completed 1,200 full-speed AI steps.

### High-frequency redstone

Caching reduced Bamboo’s mean CPU use from 0.75 to 0.16 cores for 1,600 wire clocks and from 1.01 to 0.10 cores for 128 arrays.

With **8,000 wire clocks**, Bamboo sustained 20.00 TPS using **0.82 cores** with caching. Paper and Folia used 2.39 and 2.49 cores with Alternate Current.

For **15×15 redstone arrays** we checked every output in three 60-second runs per load. The highest loads to reach 19.90 TPS in every run were **2,304 arrays for Bamboo, 960 for Paper and 960 for Folia**.

| Arrays · median TPS | Bamboo cache on | Paper Alternate Current | Folia Alternate Current |
|---:|---:|---:|---:|
| 1,024 | **20.00** | 18.55 | 18.55 |
| 1,536 | **20.00** | 12.70 | 13.16 |
| 2,048 | **20.00** | 10.04 | 10.24 |
| 2,560 | **18.59** | 8.02 | 8.02 |

[Full results and methodology](docs/benchmarks.md) · [Array load chart](docs/bench/array-limits.svg) · [Individual runs](docs/bench/array-limits.json)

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
| Interface | [C ABI 1.3 (preview)](docs/plugin-api-1.3.md), [header](crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h) | WIT package `bamboo:plugin@1.3.0`, generated from the C ABI |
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

- The gold-jointed bamboo mark takes inspiration from the Minecraft bamboo item texture. The original texture is © Mojang.
- The data in `crates/mc-bamboo-data/src/generated/` comes from the official server; the related rights belong to Mojang.
- `apps/desktop/src/assets/fonts/` is [Fusion Pixel Font](https://github.com/TakWolf/fusion-pixel-font); licenses are in `licenses/` next to it.
- `tools/readme-charts/glyphs.json.gz` and `site/fonts/` are exported from Fusion Pixel Font under the same licenses, see `licenses/` in each directory.

The desktop app, website and README share [one 32×32 bamboo sprite](apps/desktop/src/art/pixels.ts). Run `node apps/desktop/scripts/make-icon.mjs` to regenerate the app icons and `python3 tools/readme-charts/charts.py` to update the SVGs.

Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.
