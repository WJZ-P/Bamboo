#!/usr/bin/env python3
"""Summarize raw per-tick samples from the dimension load tests."""

import argparse
from collections import defaultdict
from datetime import datetime, timedelta
from math import ceil
from pathlib import Path
import re

ANSI = re.compile(r"\x1b\[[0-9;]*m")
FIELD = re.compile(r'(\w+)=("[^"]*"|[^ ]+)')
DIMENSIONS = ("overworld", "the_nether", "the_end")


def events(path):
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = ANSI.sub("", raw)
        if "bench " in line or "starting " in line:
            timestamp = datetime.fromisoformat(line.split()[0].replace("Z", "+00:00"))
            fields = {key: value.strip('"') for key, value in FIELD.findall(line)}
            yield timestamp, line, fields


def distribution(label, samples):
    if not samples:
        print(f"{label} n=0")
        return
    ns = sorted(samples)
    def percentile(fraction):
        return ns[ceil(len(ns) * fraction) - 1] / 1e6

    print(
        f"{label} n={len(ns)} mean_ms={sum(ns) / len(ns) / 1e6:.6f}"
        f" p50_ms={percentile(.50):.6f} p95_ms={percentile(.95):.6f} p99_ms={percentile(.99):.6f}"
        f" max_ms={percentile(1):.6f} over_50ms={sum(value > 50_000_000 for value in ns)}"
    )


def report(ticks, islands):
    total = [int(fields["elapsed_ns"]) for _, fields in ticks]
    master = [int(fields["master_ns"]) for _, fields in ticks]
    if not total:
        raise SystemExit("no tick samples in the selected window")
    distribution("tick", total)
    distribution("master", master)
    print(f"master_share_pct={100 * sum(master) / sum(total):.6f}")
    numbers = {fields["tick"] for _, fields in ticks}
    by_dimension = defaultdict(list)
    for _, fields in islands:
        if fields["tick"] in numbers:
            by_dimension[fields["dim"]].append(int(fields["busy_ns"]))
    for dim in DIMENSIONS:
        distribution(dim, by_dimension[dim])


def event_with(rows, name):
    matches = [(at, fields) for at, line, fields in rows if name in line]
    if len(matches) != 1:
        raise SystemExit(f"expected exactly one '{name}', got {len(matches)}")
    return matches[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server_log", type=Path)
    parser.add_argument("client_log", type=Path)
    parser.add_argument("--start", type=float, default=45.0, help="seconds after client start")
    parser.add_argument("--end", type=float, default=85.0, help="seconds after client start")
    parser.add_argument("--portal", action="store_true", help="select windows around portal entry")
    args = parser.parse_args()
    server = list(events(args.server_log))
    client = list(events(args.client_log))
    ticks = [(at, fields) for at, line, fields in server if "bench tick " in line]
    islands = [(at, fields) for at, line, fields in server if "bench island " in line]
    arrived = [(at, fields) for at, line, fields in client if "bench bot arrived " in line]
    if not args.portal:
        client_start, _ = event_with(client, "starting ")
        start = client_start + timedelta(seconds=args.start)
        end = client_start + timedelta(seconds=args.end)
        latest = {fields["bot"]: fields["dim"] for at, fields in arrived if at < start}
        print(f"nether_arrivals={sum(dim == 'minecraft:the_nether' for dim in latest.values())}"
              f" end_arrivals={sum(dim == 'minecraft:the_end' for dim in latest.values())}")
        report([(at, fields) for at, fields in ticks if start <= at < end], islands)
        return

    entry_time, entry = event_with(server, "bench portal entry ")
    if any(at < entry_time or fields["bot"] != "0" for at, fields in arrived):
        raise SystemExit("a bot crossed dimensions outside the portal probe")
    arrival, position = event_with(client, "bench portal position ")
    center, chunk = event_with(client, "bench portal center chunk ")
    entry_tick = int(entry["tick"])
    print(f"entry_tick={entry_tick} position_ns={position['elapsed_ns']} center_ns={chunk['elapsed_ns']}"
          f" after_respawn_ns={chunk['after_respawn_ns']} center={chunk['x']},{chunk['z']}")
    windows = [
        ("before", lambda at, tick: entry_tick - 100 <= tick < entry_tick),
        ("waiting", lambda at, tick: tick >= entry_tick and at <= arrival),
        ("first_chunk", lambda at, tick: arrival < at <= center),
        ("after", lambda at, tick: center < at <= center + timedelta(seconds=5)),
    ]
    for label, in_window in windows:
        selected = [(at, fields) for at, fields in ticks if in_window(at, int(fields["tick"]))]
        if selected:
            print(f"{label} ticks={selected[0][1]['tick']}..{selected[-1][1]['tick']}")
            report(selected, islands)


if __name__ == "__main__":
    main()
