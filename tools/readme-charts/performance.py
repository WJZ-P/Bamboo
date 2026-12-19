"""Selected README comparisons. Full measurements live in docs/bench."""

import statistics

SERVERS = ("bamboo", "paper", "folia")


def row(*cells):
    return "| " + " | ".join(str(c) for c in cells) + " |"


def highlights(results, groups, lang):
    zh = lang == "zh"
    cores = results["machine"]["cores"]
    metrics = {(s["id"], m["id"]): m for s in results["scenarios"] for m in s["metrics"]}
    cases = {(g["kind"], g["count"], c["server"], c["mode"]): c
             for g in groups for c in g["cases"]}

    def field(kind, count, server, mode, metric):
        return statistics.median(r[metric] for r in cases[kind, count, server, mode]["runs"])

    table = [
        "### 性能亮点" if zh else "### Performance highlights",
        "",
        row("场景与指标" if zh else "Workload and metric", "Bamboo", "Paper", "Folia"),
        "|---|---:|---:|---:|",
    ]

    def comparison(label, values, fmt=".2f", lower=False):
        # Compare at display precision so rounding cannot turn a tie into a win.
        values = [round(v, 0 if fmt == ",.0f" else 2) for v in values]
        if all((values[0] < v if lower else values[0] > v) for v in values[1:]):
            first, *others = [format(v, fmt) for v in values]
            table.append(row(label, f"**{first}**", *others))

    for scenario, metric, label, fmt in [
        ("startup-idle", "join_secs", "启动到可进服（秒）" if zh else "Cold start to join (s)", ".2f"),
        ("startup-idle", "idle_cpu", "空载 CPU（单核 %）" if zh else "Idle CPU (% of one core)", ".2f"),
        ("startup-idle", "idle_memory", "空载 RSS（MiB）" if zh else "Idle RSS (MiB)", ",.0f"),
        ("explore-20", "tps", "20 人飞行跑图 · TPS" if zh else "20 flying players · TPS", ".2f"),
        ("spread-200", "memory", "200 人分散 · 峰值 RSS（MiB）" if zh else "200 spread-out players · peak RSS (MiB)", ",.0f"),
    ]:
        data = metrics[scenario, metric]
        comparison(label, [data["median"][s] for s in SERVERS], fmt, data["better"] == "lower")

    for n in (2500, 5000):
        comparison(f"单区块 {n:,} 只僵尸 · TPS" if zh else f"{n:,} zombies in one chunk · TPS",
                   [cases["crowd", n, s, "default"]["median_tps"] for s in SERVERS])
    comparison("5,000 只僵尸 · 峰值 RSS（MiB）" if zh else "5,000 zombies · peak RSS (MiB)",
               [field("crowd", 5000, s, "default", "rss_mib_peak") for s in SERVERS], ",.0f", True)
    cpu = field("crowd", 5000, "bamboo", "default", "cpu_cores")
    tps = cases["crowd", 5000, "bamboo", "default"]["median_tps"]
    table += [
        "",
        (f"**单区块 5,000 只僵尸**时，Bamboo 以平均 {cpu:.2f} 核（整机 {cores} 核的 {cpu*100/cores:.1f}%）"
         f"维持 {tps:.2f} TPS。AI 和移动分给多个线程，推挤按目标分组并行计算。"
         "[逐只观测](docs/benchmarks.md#5000-只时每只僵尸还在执行-ai-吗)中，每只僵尸都执行了 1,200 次全速 AI。"
         if zh else f"With **5,000 zombies in one chunk**, Bamboo sustained {tps:.2f} TPS on an average of "
         f"{cpu:.2f} cores ({cpu*100/cores:.1f}% of {cores} cores). AI and movement run across multiple threads, "
         "with pushes grouped by target. In the [activity probe](docs/benchmarks.md#5000-只时每只僵尸还在执行-ai-吗), "
         "every zombie completed 1,200 full-speed AI steps."),
        "",
        "### 高频红石" if zh else "### High-frequency redstone",
        "",
    ]
    line_on, line_off = (field("clocks", 1600, "bamboo", mode, "cpu_cores") for mode in ("cache", "uncached"))
    on, off = (field("arrays", 128, "bamboo", mode, "cpu_cores") for mode in ("cache", "uncached"))
    table.append(
        f"开启缓存后，Bamboo 在 1,600 台直线时钟下的平均 CPU 占用从 {line_off:.2f} 核降至 {line_on:.2f} 核，"
        f"在 128 台阵列下从 {off:.2f} 核降至 {on:.2f} 核。"
        if zh else f"Caching reduced Bamboo’s mean CPU use from {line_off:.2f} to {line_on:.2f} cores for 1,600 wire clocks "
        f"and from {off:.2f} to {on:.2f} cores for 128 arrays."
    )

    pressure = next((g for g in results.get("clock_pressure") or [] if g["count"] == 8000), None)
    if pressure:
        clock = {c["server"]: c for c in pressure["cases"]}
        mean = {s: statistics.median(r["cpu_cores"] for r in clock[s]["runs"]) for s in SERVERS}
        rate = clock["bamboo"]["median_tps"]
        if rate >= 19.90 and mean["bamboo"] < min(mean["paper"], mean["folia"]):
            table += [
                "",
                (f'**8,000 台直线时钟**同时工作时，Bamboo 开缓存以平均 **{mean["bamboo"]:.2f} 核**维持 {rate:.2f} TPS。'
                 f'Paper 和 Folia 开启 Alternate Current 后分别使用 {mean["paper"]:.2f} 核和 {mean["folia"]:.2f} 核。'
                 if zh else f'With **8,000 wire clocks**, Bamboo sustained {rate:.2f} TPS using **{mean["bamboo"]:.2f} cores** '
                 f'with caching. Paper and Folia used {mean["paper"]:.2f} and {mean["folia"]:.2f} cores with Alternate Current.'),
            ]
            rss = [statistics.median(r["rss_mib_peak"] for r in clock[s]["runs"]) for s in SERVERS]
            if round(rss[0]) < min(map(round, rss[1:])):
                table.append(
                    f"三轮峰值 RSS 的中位数为 Bamboo **{rss[0]:,.0f} MiB**、Paper {rss[1]:,.0f} MiB、Folia {rss[2]:,.0f} MiB。"
                    if zh else f"Median peak RSS was **{rss[0]:,.0f} MiB** for Bamboo, {rss[1]:,.0f} MiB for Paper "
                    f"and {rss[2]:,.0f} MiB for Folia."
                )
    if results.get("array_limits"):
        base = next(g for g in groups if g["kind"] == "arrays" and g["count"] == 128)
        loads = {
            g["count"]: {c["server"]: c for c in g["cases"] if c["mode"] in ("cache", "ac")}
            for g in [base, *results["array_limits"]]
        }
        stable = {
            s: max(n for n, group in loads.items() if min(r["tps"] for r in group[s]["runs"]) >= 19.90)
            for s in SERVERS
        }
        table += [
            "",
            ("**15×15 红石阵列**每档每家测 3 轮，每轮 60 秒，逐台检查末端更新。三轮均达到 19.90 TPS 的最高实测档为 "
             f'**Bamboo {stable["bamboo"]:,} 台、Paper {stable["paper"]:,} 台、Folia {stable["folia"]:,} 台**。'
             if zh else "For **15×15 redstone arrays** we checked every output in three 60-second runs per load. "
             f'The highest loads to reach 19.90 TPS in every run were **{stable["bamboo"]:,} arrays for Bamboo, '
             f'{stable["paper"]:,} for Paper and {stable["folia"]:,} for Folia**.'),
            "",
            row("阵列数 · TPS 中位数" if zh else "Arrays · median TPS", "Bamboo 缓存开" if zh else "Bamboo cache on",
                "Paper Alternate Current", "Folia Alternate Current"),
            "|---:|---:|---:|---:|",
        ]
        for n, group in sorted(loads.items()):
            if n % 512 == 0 or n in (stable["bamboo"], max(loads)):
                comparison(f"{n:,}", [group[s]["median_tps"] for s in SERVERS])
    table += [
        "",
        ("[完整结果与测试条件](docs/benchmarks.md) · [阵列负载图](docs/bench/array-limits.svg) · [逐轮数据](docs/bench/array-limits.json)"
         if zh else "[Full results and methodology](docs/benchmarks.md) · [Array load chart](docs/bench/array-limits.svg) · [Individual runs](docs/bench/array-limits.json)"),
    ]
    return "\n".join(table)
