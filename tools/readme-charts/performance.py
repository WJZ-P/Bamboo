"""README performance tables. All values come from validated benchmark groups."""

import statistics

SERVERS = ("bamboo", "paper", "folia")


def highlights(results, groups, lang):
    """Render the same metrics and configuration labels in both READMEs."""
    zh = lang == "zh"
    cores = results["machine"]["cores"]
    metrics = {(s["id"], m["id"]): m["median"]
               for s in results["scenarios"] for m in s["metrics"]}
    cases = {(g["kind"], g["count"], c["server"], c["mode"]): c
             for g in groups for c in g["cases"]}

    def row(*cells):
        return "| " + " | ".join(str(c) for c in cells) + " |"

    def triple(values):
        return [f"**{values[0]}**", *values[1:]]

    def series(scenario, metric, label, fmt, divisor=1):
        values = metrics[scenario, metric]
        table.append(row(label, *triple([format(values[s] / divisor, fmt) for s in SERVERS])))

    table = [
        "### 启动、跑图与多人游戏" if zh else "### Startup, exploration and multiplayer",
        "",
        row("场景与指标" if zh else "Workload and metric", "Bamboo", "Paper", "Folia"),
        "|---|---:|---:|---:|",
    ]
    series("startup-idle", "join_secs", "启动到可进服（秒）" if zh else "Cold start to join (s)", ".2f")
    series("startup-idle", "idle_cpu", "空载 CPU（单核 %）" if zh else "Idle CPU (% of one core)", ".2f")
    series("startup-idle", "idle_memory", "空载 RSS（MiB）" if zh else "Idle RSS (MiB)", ",.0f")
    series("explore-20", "tps", "20 人飞行跑图 · TPS" if zh else "20 flying players · TPS", ".2f")
    series("explore-20", "chunks_per_sec", "跑图 · 区块包/秒" if zh else "Exploration · chunks/s", ",.0f")
    for n in (50, 100, 200):
        series(f"spread-{n}", "tps", f"{n} 人分散 · TPS" if zh else f"{n} spread-out players · TPS", ".2f")
    series("spread-200", "command_rtt_p99", "200 人 · 命令 p99（ms）" if zh else "200 players · command p99 (ms)", ",.1f")
    series("spread-200", "cpu", "200 人 · CPU（核）" if zh else "200 players · CPU (cores)", ".2f", 100)
    series("spread-200", "memory", "200 人 · 峰值 RSS（MiB）" if zh else "200 players · peak RSS (MiB)", ",.0f")
    table += ["",
              "### 单区块僵尸" if zh else "### Zombies in one chunk", "",
              row("数量" if zh else "Count", "Bamboo TPS", "Paper TPS", "Folia TPS"),
              "|---:|---:|---:|---:|"]
    for n in sorted(g["count"] for g in groups if g["kind"] == "crowd"):
        values = [f"{cases['crowd', n, s, 'default']['median_tps']:.2f}" for s in SERVERS]
        table.append(row(f"{n:,}", *triple(values)))

    table += ["", "**5,000 只僵尸的服务端开销**" if zh else "**Server cost with 5,000 zombies**", "",
              row("指标" if zh else "Metric", "Bamboo", "Paper", "Folia"), "|---|---:|---:|---:|"]
    def med(server, field):
        return statistics.median(r[field] for r in cases["crowd", 5000, server, "default"]["runs"])
    cpu = [med(s, "cpu_cores") for s in SERVERS]
    table += [
        row("平均 CPU（核）" if zh else "Mean CPU (cores)", *triple([f"{x:.2f}" for x in cpu])),
        row("单核为 100%" if zh else "One core = 100%", *triple([f"{x*100:.1f}%" for x in cpu])),
        row(f"占整机 {cores} 核" if zh else f"Share of {cores} CPU cores", *triple([f"{x*100/cores:.1f}%" for x in cpu])),
        row("假玩家另用 CPU（核）" if zh else "Bot CPU separately (cores)",
            *triple([f"{med(s,'bot_cpu_cores'):.2f}" for s in SERVERS])),
        row("峰值 RSS（MiB）" if zh else "Peak RSS (MiB)", *triple([f"{med(s,'rss_mib_peak'):,.0f}" for s in SERVERS])),
        "",
        ("CPU 按服务端进程的 CPU 时间除以采样时长计算，假玩家另计。整机占比按核数折算。"
         "Bamboo 使用更多 CPU，同时完成更多游戏刻。"
         if zh else "CPU is server process CPU time divided by elapsed time, excluding the bot. "
         "The machine share divides that figure by the core count. Bamboo uses more CPU while processing more ticks."),
        "",
        ("即使所有僵尸在一个区块，Bamboo 仍能把 AI 和移动分给多个线程。"
         "默认每只每刻最多处理 8 次推挤，按目标分组后，独立的速度更新可以并行计算。"
         if zh else "Bamboo processes AI and movement across multiple threads even within one chunk. "
         "The default limit is eight pushes per mob per tick. Independent velocity changes are grouped by target and applied in parallel."),
        "",
        ("[逐只观测](docs/benchmarks.md#5000-只时每只僵尸还在执行-ai-吗)中，5,000 只僵尸各执行了 1,200 次全速 AI。"
         "4,968 只离起点至少 2 格，32 只被挡在墙角。"
         if zh else "In the [activity probe](docs/benchmarks.md#5000-只时每只僵尸还在执行-ai-吗), "
         "all 5,000 zombies ran 1,200 full-speed AI steps. 4,968 moved at least two blocks from their starting point and 32 were blocked in corners."),
        "",
    ]
    if "serial" in results:
        serial = results["serial"][0]["cases"][0]
        single_tps = serial["median_tps"]
        single_cores = statistics.median(r["cpu_cores"] for r in serial["runs"])
        busy = med("bamboo", "island_busy_mean_ms")
        summary = (
            f"7 条实体线程下，每刻岛线程平均忙碌 {busy:.2f} ms。"
            f"[单线程精确模式](docs/bench/entity-serial.json)为 {single_tps:.2f} TPS、{single_cores:.2f} 核。"
            "两种模式提交实体变化的时机不同。"
            if zh else
            f"With seven entity threads, the region was busy for {busy:.2f} ms per tick. "
            f"[Single-threaded precise mode](docs/bench/entity-serial.json) ran at {single_tps:.2f} TPS on {single_cores:.2f} core. "
            "The two modes differ in when they apply entity changes."
        )
        table.extend([summary, ""])
    table.extend(["### 高频红石" if zh else "### High-frequency redstone", ""])
    table += [row("服务端与配置" if zh else "Server and mode",
                  "1,600 台直线时钟 · TPS" if zh else "1,600 wire clocks · TPS",
                  "128 台 15×15 阵列 · TPS" if zh else "128 grids of 15×15 · TPS"),
              "|---|---:|---:|"]
    for server, mode, label in [
        ("bamboo", "cache", "Bamboo 缓存开" if zh else "Bamboo cache on"),
        ("bamboo", "uncached", "Bamboo 缓存关" if zh else "Bamboo cache off"),
        ("paper", "vanilla", "Paper 默认" if zh else "Paper default"),
        ("paper", "ac", "Paper Alternate Current"),
        ("folia", "vanilla", "Folia 默认" if zh else "Folia default"),
        ("folia", "ac", "Folia Alternate Current"),
    ]:
        values = []
        for kind, count in [("clocks", 1600), ("arrays", 128)]:
            case = cases.get((kind, count, server, mode))
            values.append(f"{case['median_tps']:.2f}" if case else "—")
        table.append(row(label, *values))
    def redstone_cpu(kind, count, mode):
        return statistics.median(r["cpu_cores"] for r in cases[kind, count, "bamboo", mode]["runs"])

    on, off = (redstone_cpu("arrays", 128, m) for m in ("cache", "uncached"))
    line_on, line_off = (redstone_cpu("clocks", 1600, m) for m in ("cache", "uncached"))
    table += ["", (f"开启缓存后，Bamboo 在 1,600 台直线时钟下的平均 CPU 占用从 {line_off:.2f} 核降至 {line_on:.2f} 核，"
                   f"在 128 台阵列下从 {off:.2f} 核降至 {on:.2f} 核。每台机器都检查了末端红石线更新。"
                   if zh else f"Caching reduced Bamboo’s mean CPU use from {line_off:.2f} to {line_on:.2f} cores for 1,600 clocks "
                   f"and from {off:.2f} to {on:.2f} cores for 128 arrays. We checked every circuit for updates at the far end."),
              "", ("[测试方法和限制](docs/benchmarks.md) · [实体和红石逐轮数据](docs/bench/stress.json)"
                   if zh else "[Method and limitations](docs/benchmarks.md) · [Entity and redstone runs](docs/bench/stress.json)")]
    if results.get("array_limits"):
        base = next(g for g in groups if g["kind"] == "arrays" and g["count"] == 128)
        loads = [base, *results["array_limits"]]
        cases_by_load = {
            g["count"]: {c["server"]: c for c in g["cases"] if c["mode"] in ("cache", "ac")}
            for g in loads
        }
        # Keep the three-run floor distinct from the median threshold. Small
        # variations in packet timing can round a median up to 20.00 TPS.
        def floor(n, server):
            return min(r["tps"] for r in cases_by_load[n][server]["runs"])

        full = 19.90
        high = max(cases_by_load)
        stable = {s: max(n for n in cases_by_load if floor(n, s) >= full) for s in SERVERS}
        med_max = max(n for n, group in cases_by_load.items() if group["bamboo"]["median_tps"] >= full)
        table += [
            "", "### 15×15 红石阵列的负载上限" if zh else "### Capacity of 15×15 redstone arrays", "",
            ("每档每家测 3 轮，每轮 60 秒。以每轮都达到 19.90 TPS（目标的 99.5%）为准，"
             f'最高通过档为 **Bamboo {stable["bamboo"]:,} 台、Paper {stable["paper"]:,} 台、Folia {stable["folia"]:,} 台**。'
             if zh else "We measured three 60-second runs per load. The highest loads to sustain at least 19.90 TPS "
             f'(99.5% of target) in every run were **{stable["bamboo"]:,} arrays for Bamboo, {stable["paper"]:,} for Paper and {stable["folia"]:,} for Folia**.'),
            "",
            ("下表为 TPS 中位数。AC 指 Alternate Current。" if zh else "The table shows median TPS. AC means Alternate Current."),
            "",
            row("阵列数" if zh else "Arrays", "Bamboo 缓存开" if zh else "Bamboo cache on", "Paper AC", "Folia AC"),
            "|---:|---:|---:|---:|",
        ]
        for n, group in sorted(cases_by_load.items()):
            table.append(row(f'{n:,}', *(f'{group[s]["median_tps"]:.2f}' for s in SERVERS)))
        note = ""
        if med_max > stable["bamboo"]:
            worst = floor(med_max, "bamboo")
            note = (f"Bamboo 在 {med_max:,} 台时有一轮降至 {worst:.2f} TPS。" if zh else
                    f"One Bamboo run at {med_max:,} arrays dipped to {worst:.2f} TPS. ")
        high_cpu = [statistics.median(r["cpu_cores"] for r in cases_by_load[high][s]["runs"]) for s in SERVERS]
        cpu_text = "、".join(f"{v:.2f}" for v in high_cpu) if zh else ", ".join(f"{v:.2f}" for v in high_cpu)
        table += [
            "",
            note + (f"在 **{high:,} 台**时，三家共 9 轮均低于 19.90 TPS，每台阵列的末端都持续更新。"
                    f"Bamboo、Paper、Folia 的服务端平均占用分别为 {cpu_text} 核。"
                    if zh else f"At **{high:,} arrays**, all nine runs fell below 19.90 TPS with every circuit output active. "
                    f"Mean server CPU use was {cpu_text} cores for Bamboo, Paper and Folia, respectively."),
            "",
            ("[阵列负载图](docs/bench/array-limits.svg) · [逐轮 TPS、CPU 和末端更新](docs/bench/array-limits.json)"
             if zh else "[Load chart](docs/bench/array-limits.svg) · [TPS, CPU and output updates by run](docs/bench/array-limits.json)"),
        ]
    return "\n".join(table)
