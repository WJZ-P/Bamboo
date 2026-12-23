"""Summarize validated three-round measurements and draw the TPS comparison."""
import argparse
import json
import re
import statistics
import sys
from pathlib import Path

import bench
import stress

sys.path.insert(0, str(bench.REPO / "tools/readme-charts"))
import charts

LABELS = {"crowd": "单区块僵尸", "clocks": "侦测器时钟", "arrays": "15×15 红石阵列"}
MODES = {"default": "", "cache": "Cache ON", "uncached": "Cache OFF",
         "vanilla": "Vanilla", "ac": "Alternate Current"}


def stage_means(log, start, end):
    """Average complete profile intervals, weighted by their sample counts."""
    pattern = re.compile(
        r"^\s*([\d.]+)\s+(entity_compute|entity_commit|entity_sync_and_tracking|tick_total)"
        r"\s+(?:count|samples)=(\d+)\s+mean=\s*([\d.]+)")
    totals, counts = {}, {}
    for line in log:
        match = pattern.match(line)
        if not match:
            continue
        at, phase, count, mean = match.groups()
        if start + 9.5 <= float(at) <= end + 1.0 and int(count):
            counts[phase] = counts.get(phase, 0) + int(count)
            totals[phase] = totals.get(phase, 0) + float(mean) * int(count)
    return {key: round(totals[key] / n, 4) for key, n in counts.items()}


def collect(root, servers=("bamboo", "paper", "folia"), *, optimized=False, counts=None):
    groups = {}
    power_by_kind = {}
    for file in sorted(root.glob("*/*/round-*/result.json")):
        data = json.loads(file.read_text())
        name = data["scenario"]
        if name.startswith("pilot-") or not data.get("accepted"):
            continue
        kind, count, mode = name.split("-")
        if counts is not None and (kind, int(count)) not in counts:
            continue
        error = stress.failure(data, kind, int(count))
        error = error or stress.resource_error(data, kind)
        if error:
            raise ValueError(f"{file}: {error}")
        client = data["client"]
        if client["to_secs"] - client["from_secs"] != 60:
            raise ValueError(f"{file}: expected a 60 s window")
        record = {key: data[key] for key in ("round", "attempt", "noise_pct")}
        power = (data.get("machine_before") or {}).get("power")
        if power and (data.get("machine_after") or {}).get("power"):
            # A machine can switch power source between two complete runs.
            # Do not silently combine different operating modes in a sweep.
            if power_by_kind.setdefault(kind, power) != power:
                raise ValueError(f"{file}: mixed power profiles for {kind}")
            record["power"] = power
        record.update(tps=bench.player_tps(data), cpu_cores=data["window"]["cpu_cores"],
                      rss_mib_peak=data["window"]["rss_mib_peak"],
                      tick_intervals=client["tick_intervals"],
                      client_tps=client["tps_packets"],
                      island_tps=(data.get("self_report") or {}).get("single_island_tps",
                          (data.get("self_report") or {}).get("island_tps_weighted")),
                      window=[client["from_secs"], client["to_secs"]])
        record["bot_cpu_cores"] = (data.get("bots_window") or {}).get("cpu_cores")
        record["cpu_span_secs"] = data["window"]["span_secs"]
        if kind == "crowd":
            record["entity_counts"] = client["entity_counts"]
            record["tps_game_time"] = client["tps_game_time"]
            report = data.get("self_report") or {}
            if data["server"] == "bamboo":
                record["island_busy_mean_ms"] = report.get("island_busy_mean")
                log = file.with_name("server.log")
                if log.exists() and "client_began_uptime" in data:
                    base = data["client_began_uptime"]
                    with log.open() as lines:
                        record["stage_mean_ms"] = stage_means(
                            lines, base + client["from_secs"], base + client["to_secs"])
            elif data["server"] == "folia":
                # Archived raw console reports can predate the ANSI-aware parser.
                parsed = bench.folia_report(report.get("raw", []))
                record["median_region_tps"] = parsed.get("median_region_tps")
        else:
            if optimized or "system_busy_5s_peak_pct" in data["window"]:
                record["stop_secs"] = data.get("stop_secs")
                for field in ("system_busy_pct", "system_busy_peak_pct", "system_busy_5s_peak_pct"):
                    record[field] = data["window"].get(field)
                if data["server"] == "bamboo":
                    record["island_busy_mean_ms"] = data["self_report"].get("island_busy_mean")
            changes = client["watched_changes"]
            record.update(active=len(changes), updates_min=min(changes),
                          updates_mean=statistics.mean(changes), updates_max=max(changes),
                          updates_median=statistics.median(changes),
                          away_reports=(data.get("self_report") or {}).get("away_reports", 0))
        key = (kind, int(count))
        groups.setdefault(key, {}).setdefault((data["server"], mode), []).append(record)
    if counts is not None and counts - groups.keys():
        raise ValueError(f"Missing measurements for {sorted(counts - groups.keys())}")
    result = []
    for kind, count in sorted(groups, key=lambda k: (list(LABELS).index(k[0]), k[1])):
        variants = groups[kind, count]
        cases = []
        for server in servers:
            if optimized and kind != "crowd":
                modes = ["cache" if server == "bamboo" else "ac"]
            elif kind == "crowd":
                modes = ["default"]
            elif server == "bamboo":
                modes = ["cache", "uncached"] if (kind == "arrays" or (server, "uncached") in variants) else ["cache"]
            else:
                modes = ["vanilla", "ac"]
            for mode in modes:
                runs = variants.get((server, mode), [])
                if sorted(r["round"] for r in runs) != [1, 2, 3]:
                    raise ValueError(f"Incomplete: {kind}-{count} {server} {mode}")
                cases.append(dict(server=server, mode=mode, runs=runs,
                                  median_tps=statistics.median(r["tps"] for r in runs)))
        result.append(dict(kind=kind, count=count, cases=cases))
    if not result:
        raise ValueError("No accepted measurements")
    return result


def tps_bar(svg, x, right, top, case, color):
    def at(tps):
        return x + (right - x) * min(20, tps) / 20
    value = case["median_tps"]
    svg.block(x, top, at(value) - x, 18, color)
    points = [at(r["tps"]) for r in case["runs"]]
    svg.hline(min(points), max(points), top + 9, svg.colors["text"], 2)
    for point in (min(points), max(points)):
        svg.vline(point, top + 3, top + 15, svg.colors["text"])
    svg.text(right + 14, top + 3, f"{value:.2f}", 1)


def render_panel(svg, top, desc):
    svg.height = top + charts.PAD
    panel = charts.Svg(svg.glyphs, charts.W, "light")
    panel.panel(0, 0, charts.W, svg.height)
    svg.parts = panel.parts + svg.parts
    return svg.render("Bamboo / Paper / Folia", " · ".join(desc))


def draw(groups):
    glyphs = charts.Glyphs()
    svg = charts.Svg(glyphs, charts.W, "light")
    left = charts.PAD + 8
    x, right = left + 232, charts.W - charts.PAD - 85
    top = charts.header(svg, "实体拥挤与高频红石", "玩家看到的 TPS · 每组 3 轮，每轮采样 60 秒，条形为中位数，细线为范围")
    desc = []
    for group in groups:
        title = f'{LABELS[group["kind"]]} × {group["count"]}'
        svg.text(left, top, title, 2)
        desc.append(title)
        top += 38
        ranks = charts.rank_series([round(c["median_tps"], 2) for c in group["cases"]])
        for case, color in zip(group["cases"], ranks):
            server = case["server"]
            label = (charts.SERVER_NAMES[server] + " " + MODES[case["mode"]]).strip()
            value = case["median_tps"]
            svg.text(left, top + 3, label, 1)
            tps_bar(svg, x, right, top, case, color)
            desc.append(f"{label} {value:.2f}")
            top += 27
        top += 16
    return render_panel(svg, top, desc)


def narrow_bar(svg, x, top, width, case, color):
    svg.well(x, top, width, 14)
    room = width - 4
    at = lambda tps: x + 2 + round(room * min(20, tps) / 40) * 2
    svg.block(x + 2, top + 2, max(at(case["median_tps"]) - x - 2, 4), 10, color, outline=False)
    points = [at(r["tps"]) for r in case["runs"]]
    if max(points) > min(points):
        svg.hline(min(points), max(points), top + 6, svg.colors["text"])
        for point in (min(points), max(points)):
            svg.vline(min(point, x + width - 4), top + 4, top + 10, svg.colors["text"])


def narrow_draw(groups):
    """文档页在手机上用的竖排版，内容同 draw()。"""
    svg, top = charts.narrow_chart(charts.Glyphs(), "light", "实体拥挤与高频红石",
                                   "玩家看到的 TPS，满格 20。每组 3 轮，每轮采样 60 秒，条形为中位数，细线为范围")
    left, width = charts.NARROW_PAD, charts.NARROW_INNER
    desc = []
    for group in groups:
        title = f'{LABELS[group["kind"]]} × {group["count"]:,}'
        svg.text(left, top, title, 1)
        desc.append(title)
        top += 18
        ranks = charts.rank_series([round(c["median_tps"], 2) for c in group["cases"]])
        for case, color in zip(group["cases"], ranks):
            label = (charts.SERVER_NAMES[case["server"]] + " " + MODES[case["mode"]]).strip()
            svg.text(left, top, label, 1, svg.colors["dim"])
            svg.text(left + width, top, f'{case["median_tps"]:.2f}', 1, anchor="end")
            narrow_bar(svg, left, top + 14, width, case, color)
            desc.append(f'{label} {case["median_tps"]:.2f}')
            top += 32
        top += 8
    return charts.finish(svg, top + 2, "Bamboo / Paper / Folia", " · ".join(desc))


def narrow_limits(groups):
    svg, top = charts.narrow_chart(
        charts.Glyphs(), "light", "15×15 红石阵列：负载与 TPS",
        "三轮中位数，细线为最小到最大值。每轮 60 秒，满格 20 TPS。Bamboo 开缓存，Paper 和 Folia 用 Alternate Current。")
    left, width = charts.NARROW_PAD, 56
    columns = [left + charts.NARROW_INNER - width - (width + 6) * i for i in (2, 1, 0)]
    servers = ("bamboo", "paper", "folia")
    svg.text(left, top, "台数", 1)
    for x, server in zip(columns, servers):
        svg.text(x, top, charts.SERVER_NAMES[server], 1)
    top += 20
    desc = []
    for group in groups:
        svg.text(left, top + 8, str(group["count"]), 1)
        cases = {c["server"]: c for c in group["cases"] if c["mode"] in ("cache", "ac")}
        ranks = charts.rank_series([round(cases[s]["median_tps"], 2) for s in servers])
        for x, server, color in zip(columns, servers, ranks):
            value = cases[server]["median_tps"]
            svg.text(x, top, f"{value:.2f}", 1)
            narrow_bar(svg, x, top + 14, width, cases[server], color)
            desc.append(f'{group["count"]} {server} {value:.2f}')
        top += 34
    return charts.finish(svg, top + 4, "Bamboo / Paper / Folia", " · ".join(desc))


def write_charts(out, groups, limits):
    """Include the common overload point alongside the six-mode baseline."""
    comparison = list(groups)
    clocks = out / "clock-pressure.json"
    if clocks.is_file():
        comparison.extend(json.loads(clocks.read_text()))
        comparison.sort(key=lambda g: (list(LABELS).index(g["kind"]), g["count"]))
    if limits:
        comparison.append(limits[-1])
        baseline = next(g for g in groups if g["kind"] == "arrays" and g["count"] == 128)
        svg = charts.Svg(charts.Glyphs(), charts.W, "light")
        top = charts.header(svg, "15×15 红石阵列 · 负载与 TPS",
                            "三轮中位数，细线为最小到最大值 · 每轮 60 秒 · 满格 20 TPS")
        left = charts.PAD + 8
        svg.text(left, top, "阵列数", 1)
        servers = ("bamboo", "paper", "folia")
        columns = [left + 78 + i * 246 for i in range(3)]
        for x, label in zip(columns, ("Bamboo Cache ON", "Paper Alternate Current", "Folia Alternate Current")):
            svg.text(x, top, label, 1)
        top += 28
        desc = []
        for group in [baseline, *limits]:
            svg.text(left, top + 3, str(group["count"]), 1)
            cases = {c["server"]: c for c in group["cases"] if c["mode"] in ("cache", "ac")}
            ranks = charts.rank_series([round(cases[s]["median_tps"], 2) for s in servers])
            for x, server, color in zip(columns, servers, ranks):
                case = cases[server]
                tps_bar(svg, x, x + 165, top, case, color)
                desc.append(f'{group["count"]} {server} {case["median_tps"]:.2f}')
            top += 34
        (out / "array-limits.svg").write_text(render_panel(svg, top, desc))
        (out / "array-limits-narrow.svg").write_text(narrow_limits([baseline, *limits]))
    (out / "stress.svg").write_text(draw(comparison))
    (out / "stress-narrow.svg").write_text(narrow_draw(comparison))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    parser.add_argument("--out", type=Path, default=bench.REPO / "docs/bench")
    options = parser.add_mutually_exclusive_group()
    options.add_argument("--optimized-clocks", action="store_true",
                         help="publish the high-load three-server clock comparison separately")
    options.add_argument("--bamboo-only", action="store_true",
                        help="summarize a separate Bamboo-only run without changing the comparison")
    args = parser.parse_args()
    if args.bamboo_only:
        groups = collect(args.results, ("bamboo",))
        args.out.mkdir(parents=True, exist_ok=True)
        (args.out / "stress-bamboo.json").write_text(json.dumps(groups, indent=2) + "\n")
        sys.exit(0)
    args.out.mkdir(parents=True, exist_ok=True)
    base = args.out / "stress.json"
    if args.optimized_clocks:
        extra = collect(args.results, optimized=True)
        if not all(g["kind"] == "clocks" for g in extra):
            parser.error("use a separate results directory for optimized clocks")
        (args.out / "clock-pressure.json").write_text(json.dumps(extra, indent=2) + "\n")
        if not base.is_file():
            sys.exit(0)
        groups = json.loads(base.read_text())
    else:
        groups = collect(args.results)
        base.write_text(json.dumps(groups, indent=2) + "\n")
    limits = args.out / "array-limits.json"
    write_charts(args.out, groups, json.loads(limits.read_text()) if limits.is_file() else [])
