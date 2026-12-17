"""Summarize the separate 5000-zombie activity probe, never a throughput run."""
import argparse
from collections import Counter
import csv
import json
import math
import statistics
from pathlib import Path


def summarize(path):
    with path.open() as source:
        rows = list(csv.DictReader(source))
    if len(rows) != 5000 or {int(r["index"]) for r in rows} != set(range(5000)):
        raise ValueError("expected exactly 5000 distinct zombies")
    info = {"zombies": len(rows), "ticks": 1200}
    for field in ("ai_calls", "full", "decisions", "player_target", "path", "input",
                  "steps_ge_1mm", "max_offset", "travel", "gaps"):
        values = [float(r[field]) for r in rows]
        if any(not math.isfinite(v) or v < 0 for v in values):
            raise ValueError(field)
        values.sort()
        info[field] = {
            "active": sum(v > 0 for v in values),
            "min": values[0], "median": statistics.median(values), "max": values[-1],
            "total": round(math.fsum(values), 6),
        }
        if field == "max_offset":
            info["ever_at_least_blocks_from_start"] = {
                str(distance): sum(v >= distance for v in values)
                for distance in (0.001, 0.01, 0.1, 0.5, 1, 2, 5)
            }
    still = [r for r in rows if float(r["travel"]) == 0]
    info["stationary"] = {
        "zombies": len(still),
        "target_all_ticks": sum(int(r["player_target"]) == 1200 for r in still),
        "minimum_input_ticks": min((int(r["input"]) for r in still), default=None),
    }
    if "corner" in rows[0]:
        corners = Counter((r["x0"],r["z0"]) for r in still if int(r["corner"]) == 1200)
        info["stationary"].update(
            locations=[{"x":float(x),"z":float(z),"count":n}
                       for (x,z),n in sorted(corners.items())],
            push_cap_all_ticks=sum(int(r["push_cap"]) == 1200 for r in still),
            touched_wall_all_ticks=sum(int(r["touches_wall"]) == 1200 for r in still),
            corner_all_ticks=sum(int(r["corner"]) == 1200 for r in still),
            no_vertical_change=sum(r["y_min"] == r["y_max"] for r in still),
            received_horizontal_request=sum(int(r["horizontal_requests"]) > 0 for r in still),
            every_request_blocked=sum(
                int(r["horizontal_requests"]) > 0 and r["horizontal_requests"] == r["blocked"]
                for r in still
            ),
            minimum_requests=min((int(r["horizontal_requests"]) for r in still), default=None),
            maximum_requests=max((int(r["horizontal_requests"]) for r in still), default=None),
        )
    return info


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("csv", type=Path)
    print(json.dumps(summarize(parser.parse_args().csv), indent=2))
