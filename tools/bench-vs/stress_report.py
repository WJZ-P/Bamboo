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


def collect(root, servers=("bamboo", "paper", "folia")):
    groups = {}
    for file in sorted(root.glob("*/*/round-*/result.json")):
        data = json.loads(file.read_text())
        name = data["scenario"]
        if name.startswith("pilot-") or not data.get("accepted"):
            continue
        kind, count, mode = name.split("-")
        error = stress.failure(data, kind, int(count))
        if error or data["noise_pct"] > 20:
            raise ValueError(f"{file}: {error or 'noise above 20%'}")
        client = data["client"]
        if client["to_secs"] - client["from_secs"] != 60:
            raise ValueError(f"{file}: expected a 60 s window")
        record = {key: data[key] for key in ("round", "attempt", "noise_pct")}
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
            counts = client["watched_changes"]
            record.update(active=len(counts), updates_min=min(counts),
                          updates_mean=statistics.mean(counts), updates_max=max(counts),
                          updates_median=statistics.median(counts),
                          away_reports=(data.get("self_report") or {}).get("away_reports", 0))
        key = (kind, int(count))
        groups.setdefault(key, {}).setdefault((data["server"], mode), []).append(record)
    result = []
    for kind, count in sorted(groups, key=lambda k: (list(LABELS).index(k[0]), k[1])):
        variants = groups[kind, count]
        cases = []
        for server in servers:
            if kind == "crowd":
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
        for case in group["cases"]:
            server = case["server"]
            label = (charts.SERVER_NAMES[server] + " " + MODES[case["mode"]]).strip()
            value = case["median_tps"]
            svg.text(left, top + 3, label, 1)
            svg.block(x, top, (right - x) * value / 20, 18, server)
            points = [x + (right - x) * r["tps"] / 20 for r in case["runs"]]
            svg.hline(min(points), max(points), top + 9, svg.colors["text"], 2)
            for point in (min(points), max(points)):
                svg.vline(point, top + 3, top + 15, svg.colors["text"])
            svg.text(right + 14, top + 3, f"{value:.2f}", 1)
            desc.append(f"{label} {value:.2f}")
            top += 27
        top += 16
    svg.height = top + charts.PAD
    panel = charts.Svg(glyphs, charts.W, "light")
    panel.panel(0, 0, charts.W, svg.height)
    svg.parts = panel.parts + svg.parts
    return svg.render("Bamboo / Paper / Folia", " · ".join(desc))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("results", type=Path)
    parser.add_argument("--out", type=Path, default=bench.REPO / "docs/bench")
    parser.add_argument("--bamboo-only", action="store_true",
                        help="summarize a separate Bamboo-only run without changing the comparison")
    args = parser.parse_args()
    if args.bamboo_only:
        groups = collect(args.results, ("bamboo",))
        args.out.mkdir(parents=True, exist_ok=True)
        (args.out / "stress-bamboo.json").write_text(json.dumps(groups, indent=2) + "\n")
        sys.exit(0)
    groups = collect(args.results)
    picture = draw(groups)
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "stress.json").write_text(json.dumps(groups, indent=2) + "\n")
    (args.out / "stress.svg").write_text(picture)
