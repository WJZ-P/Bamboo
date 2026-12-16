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
