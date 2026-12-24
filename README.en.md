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

Bamboo is a Rust server for Minecraft Java 26.3. Players far apart can explore in parallel. When players gather in one place, multiple threads can still share mob AI and movement.

[Quick start](#quick-start) · [Desktop console](#desktop-console) · [Plugin development](#plugins) · [Documentation](docs/README.md)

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
Bamboo checks block updates, lighting, terrain, loot, menus and mob behavior against the official 26.3 server using matching inputs.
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
Bamboo sizes worker pools for your CPU. Use <code>bamboo.toml</code> to tune entity threads, mob activity distances and push limits.
<a href="docs/running.md#缺省是性能优先">Configuration</a>
</td>
<td width="33%" valign="top">
<img src="assets/readme/icons/plugin.svg" width="32" alt="" /><br />
<b>Native + WASM plugins</b><br />
The C ABI 1.4 preview has local snapshots, cancellable tasks and atomic inventory edits, with a Rust SDK and template. WASM component plugins run in a sandbox with no access to process memory, files or network; a timeout or error only replaces that instance.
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

[Explore the interactive benchmarks](https://wjz-p.github.io/Bamboo/#performance) · [Methodology and raw data](docs/benchmarks.md)

Rotate the [5,000-zombie pen](https://wjz-p.github.io/Bamboo/?scene=crowd#performance), [15×15 dust array](https://wjz-p.github.io/Bamboo/?scene=arrays#performance) or [12-block wire clock](https://wjz-p.github.io/Bamboo/?scene=clocks#performance). Compare TPS, process CPU and peak RSS by load and trial. Measured TPS drives the illustration. Mob movements and pulses are illustrative.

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

Caching reduced Bamboo’s mean CPU use from 0.76 to 0.26 cores for 1,600 wire clocks and from 1.01 to 0.24 cores for 128 arrays.

With **8,000 wire clocks**, Bamboo sustained 20.00 TPS using **0.77 cores** with caching. Paper and Folia used 2.39 and 2.49 cores with Alternate Current.
Median peak RSS was **668 MiB** for Bamboo, 1,680 MiB for Paper and 1,420 MiB for Folia.

For **15×15 redstone arrays** we checked every output in three 60-second runs per load. The highest loads to reach 19.90 TPS in every run were **2,304 arrays for Bamboo, 960 for Paper and 960 for Folia**.

| Arrays · median TPS | Bamboo cache on | Paper Alternate Current | Folia Alternate Current |
|---:|---:|---:|---:|
| 1,024 | **20.00** | 18.55 | 18.55 |
| 1,536 | **20.00** | 12.70 | 13.16 |
| 2,048 | **20.00** | 10.04 | 10.24 |
| 2,304 | **20.00** | 8.98 | 9.03 |
| 2,560 | **19.54** | 8.02 | 8.02 |
| 3,072 | **16.33** | 6.50 | 6.53 |

[Full results and methodology](docs/benchmarks.md) · [Array load chart](docs/bench/array-limits.svg) · [Individual runs](docs/bench/array-limits.json)

<!-- readme-charts:vs:end -->

### Bamboo's own optimizations

Every number below is a measurement written down in the repository's docs, before and after measured alternately on the same machine in the same time window.

<picture>
  <source media="(max-width: 640px) and (prefers-color-scheme:dark)" srcset="assets/readme/internal-en-narrow-dark.svg">
  <source media="(max-width: 640px)" srcset="assets/readme/internal-en-narrow-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/internal-en-dark.svg">
  <img src="assets/readme/internal-en-light.svg" alt="Before and after Bamboo's own optimizations" width="100%">
</picture>

Sources:
[save stall](docs/performance-optimizations.md#49-已有大存档的读写读档少扫几遍落盘少刷几次盘换-zlib-后端2026-12-04分支-perf-large-save) ·
[sleeping furnaces](docs/performance-optimizations.md#7g-会动的方块实体按事件休眠400-台熔炉-748819-µs--4850-µs--刻) ·
[path cache](docs/performance-optimizations.md#47-生物热路径寻路缓存推挤查询并行发布掉落物合并寻邻2026-12-04分支-perf-mobs) ·
[surface and carvers](docs/performance-optimizations.md#10-地表和雕刻器122-ms--17-ms--区块) ·
[exploring on a busy CPU](docs/performance-optimizations.md#59-单人跑图的-cant-keep-up刻里的活不重是每刻要等的线程排不上2026-12-06分支-explore-lag) ·
[plugin benchmarks](docs/plugin-api.md#生产实现的交替测量) ·
[new terrain](docs/performance-optimizations.md#48-新地图探索生成流水线拆开计分和逐项优化2026-12-04分支-perf-worldgen) ·
[terrain cache](docs/performance-optimizations.md#14-地形缓存改成全进程共用一份按字节封顶8-线程-rss-4882--2042-mb).
All optimizations and how to reproduce them: [performance-optimizations.md](docs/performance-optimizations.md); measurement tools: [profiling.md](docs/profiling.md).
The chart is generated by [`tools/readme-charts`](tools/readme-charts/charts.py) from [`docs/bench/bamboo-internal.json`](docs/bench/bamboo-internal.json).

## Architecture

<picture>
  <source media="(max-width: 640px) and (prefers-color-scheme:dark)" srcset="assets/readme/architecture-en-narrow-dark.svg">
  <source media="(max-width: 640px)" srcset="assets/readme/architecture-en-narrow-light.svg">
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

[Feature guide](docs/features.md) · [World saves](docs/saves.md) · [Mob activity and performance settings](docs/running.md#缺省是性能优先)

## Desktop console

Switch themes from the title bar. [Light mode](assets/readme/app-light.webp) · [Web panel for headless Linux hosts](docs/running.md#web-panel)

[Download the Windows x64 portable ZIP](https://github.com/WJZ-P/Bamboo/releases/download/v0.1.0-beta.2/bamboo-windows-x86_64.zip) · [Portable guide and migration](tools/windows/README.md). Extract everything and run `Bamboo.exe` at the root. Stop the server and close the app before copying the entire folder to move your world, settings, plugins, logs and backups. Older builds kept desktop worlds in `%APPDATA%\com.wjz.bamboo\server`. Copy that data and the old plugins into the new folder before starting it.

Start the server with `bamboo-panel` to manage its lifecycle, logs, players, world, backups, plugins and settings through an SSH tunnel in your browser. [Linux x86_64 installation and packaging](tools/linux/README.md) · [Linux builds](https://github.com/WJZ-P/Bamboo/actions/workflows/linux.yml)

<img src="assets/readme/app-overview.webp" alt="Desktop console overview: a pixel-art block world, start and stop, players online, CPU and memory, recent events" width="100%" />

<table>
<tr>
<td width="50%"><img src="assets/readme/app-players.webp" alt="Players page: health, ping and place of everyone online" /></td>
<td width="50%"><img src="assets/readme/app-world.webp" alt="World page: a map with players on it, time, weather and difficulty" /></td>
</tr>
<tr>
<td align="center">Players: health, ping, place; open one for the inventory and actions</td>
<td align="center">World: map, time and weather, rules, backups</td>
</tr>
<tr>
<td width="50%"><img src="assets/readme/app-console.webp" alt="Console page: CPU and memory charts, logs and a command line" /></td>
<td width="50%"><img src="assets/readme/app-settings.webp" alt="Settings page: vanilla settings and Bamboo's own options" /></td>
</tr>
<tr>
<td align="center">Console: charts, logs, command results</td>
<td align="center">Settings: purpose and default of every item</td>
</tr>
</table>

Screenshots come from the browser preview with the development mock backend (`pnpm dev`, see [running.md](docs/running.md)).
The UI is in Chinese. Textures, icons, the wordmark and avatars are all drawn in code; no game assets are used.

## Plugins

[Browse the catalog](https://wjz-p.github.io/Bamboo/catalog.html) · [Submit a community plugin](plugins/README.md)

Five native Rust plugins are available separately:

| Plugin | Features | Try |
|---|---|---|
| [Bamboo Lands](plugins/bamboo-lands/README.md) | Claim land and invite friends to build | `/res`, `/res info` |
| [Bamboo Essentials](plugins/bamboo-essentials/README.md) | Save named homes, return to your last location or ask to visit a player | `/sethome mine`, `/tpa Alex` |
| [Bamboo Welcome](plugins/bamboo-welcome/README.md) | Send private first-visit tips and show paginated server rules | `/welcome first`, `/rules` |
| [Bamboo Menus](plugins/bamboo-menus/README.md) | Read-only chest menus, vanilla dialogs, right-click actions, submenus and permissions | `/menu`, `/menu shortcuts` |
| [Wasm Host](docs/plugin-guide.md#装上宿主) | Lets the server load `.wasm` component plugins | Put `.wasm` files in `plugins/wasm_host/plugins/` |

They are in `optional-plugins/` of the [release packages](https://github.com/WJZ-P/Bamboo/releases). Copy the desired plugin ZIPs intact into the server’s plugin directory and restart. To build for your own platform, run `python3 tools/package-plugins.py` with Python 3.11+ and use the ZIPs in `target/plugin-packages/`.

[Host API reference](https://wjz-p.github.io/Bamboo/docs/plugin-reference.html) · [Build the SDK source bundle](docs/plugin-guide.md#导出源码开发包) · [Event reference](https://wjz-p.github.io/Bamboo/plugins.html)

[WASM API examples](https://wjz-p.github.io/Bamboo/docs/plugin-reference.html?sdk=wasm) · [WASM event registration](https://wjz-p.github.io/Bamboo/plugins.html?sdk=wasm) · [Building components](docs/plugin-guide.md#写一个-wasm-组件插件)

[Patrol and return](docs/plugin-api-1.3.md#导航与行为) · [World controls and visibility](docs/plugin-api-1.3.md#世界与观察者) · [Plugin services](docs/plugin-api-1.3.md#跨插件服务协议) · [Economy ledger](docs/plugin-api-1.3.md#经济账本)

Native and WASM plugins can run together. The native SDK has 349 host functions and 217 events; components share 346 of the functions and every event. Native plugins load directly and suit frequent callbacks. Install the optional [`wasm_host`](docs/plugin-guide.md#装上宿主) to distribute one WASM component across platforms. Bukkit and Paper plugins need porting to Bamboo’s API.

| | Native plugins | WASM component plugins |
|---|---|---|
| Interface | [C ABI 1.4 (preview)](docs/plugin-reference.md), [header](crates/mc-bamboo-plugin-abi/include/bamboo_plugin.h) | WIT package `bamboo:plugin@1.4.0`, generated from the C ABI |
| Developer tools | [Rust SDK](crates/bamboo-plugin), [template](tools/plugin-template), [test kit](crates/bamboo-plugin-test) | [Rust SDK](plugins/wasm-host/sdk), [C example](plugins/wasm-host/examples/c), [WIT contract](plugins/wasm-host/wit/1.4.0/plugin.wit) |
| Shipping | One dynamic library per platform | One `.wasm` everywhere |
| Isolation | Same process as the server | Sandbox: no process memory, files or network; 5 ms CPU budget per callback, a timeout or trap gets a new instance and only repeated ones disable that guest |
| Host functions | 349, including navigation, AI goals, world controls, visibility, services and ledgers; 125 of them added in 1.4 | 346, plus eight helpers for suggestions, network replies and the component's own data |
| Events | 217; 12 of them added in 1.4 | 217, including login, server list queries, plugin messages, windows, regions and state changes |

With a plugin tracking damage and deaths, updating the herd took 1.62 ms per tick after optimization, down from 7.18 ms. Without a plugin it took 1.61 ms:

<picture>
  <source media="(max-width: 640px) and (prefers-color-scheme:dark)" srcset="assets/readme/plugin-en-narrow-dark.svg">
  <source media="(max-width: 640px)" srcset="assets/readme/plugin-en-narrow-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="assets/readme/plugin-en-dark.svg">
  <img src="assets/readme/plugin-en-light.svg" alt="Herd update time per tick: 1.61 ms without a plugin. Tracking damage and deaths took 7.18 ms before optimization and 1.62 ms after." width="100%">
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

The server creates `server.properties` and `bamboo.toml` on first launch. Connect a Java Edition 26.3 client to `127.0.0.1:25565`.
For local offline play only, set both `server-ip=127.0.0.1` and `online-mode=false` in `server.properties`, then restart. Back up an existing world and check the [save guide](docs/saves.md) before using it.
For everyday development, `cargo run --release --bin bamboo` builds faster.

The desktop console requires Node.js and pnpm. Open a second terminal at the repository root.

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
| Plugins | Native C ABI and WASM components | Bukkit / Paper plugins | Plugins adapted to Folia’s region scheduler |
| License | AGPL-3.0-only | GPLv3[⁴](docs/folia.md#4-许可证) | GPLv3[⁴](docs/folia.md#4-许可证) |

[Region scheduling and threading](docs/folia.md) · [Plugin guide](docs/plugin-guide.md)

## Documentation

| Document | Contents |
|---|---|
| [docs/README.md](docs/README.md) | Index of all documents |
| [running.md](docs/running.md) · [configuration.md](docs/configuration.md) | Building, running, the desktop console, logs; every item of both config files |
| [features.md](docs/features.md) · [saves.md](docs/saves.md) | Feature by feature with how each is checked; save format and compatibility |
| [design.md](docs/design.md) · [architecture.md](docs/architecture.md) · [folia.md](docs/folia.md) | Server design, crate layout, the Folia study |
| [benchmarks.md](docs/benchmarks.md) | Same-machine runs against Paper and Folia: method, every run, comparability limits |
| [performance-optimizations.md](docs/performance-optimizations.md) · [profiling.md](docs/profiling.md) | Optimizations with numbers; profiler and load tools |
| [plugin-guide.md](docs/plugin-guide.md) · [plugin-api.md](docs/plugin-api.md) | Plugin tutorial and API reference |
| [upgrading.md](docs/upgrading.md) | Upgrading the game version, regenerating data, every oracle command |

## License

The code is licensed under [AGPL-3.0-only](LICENSE). Not covered by the AGPL:

- The earlier 32×32 single-stalk logo drew inspiration from the Minecraft bamboo item texture. The original texture is © Mojang.
- The benchmark scene's character, block and item textures (`tools/pages/textures.generated.json`) come from the Minecraft Java 26.3 client. Original textures © Mojang.
- The data in `crates/mc-bamboo-data/src/generated/` comes from the official server; the related rights belong to Mojang.
- `apps/desktop/src/assets/fonts/` is [Fusion Pixel Font](https://github.com/TakWolf/fusion-pixel-font); licenses are in `licenses/` next to it.
- `tools/readme-charts/glyphs.json.gz` and `site/fonts/` are exported from Fusion Pixel Font under the same licenses, see `licenses/` in each directory.

The desktop app, website and README share [a 16×16 bamboo sprite with golden joints](apps/desktop/src/art/pixels.ts). After editing `ITEMS.bamboo`, run `node apps/desktop/scripts/make-icon.mjs` to regenerate the app icons and `python3 tools/readme-charts/charts.py` to update the SVGs.

Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.
