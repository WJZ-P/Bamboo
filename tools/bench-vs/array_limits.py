"""Find a common overloaded array count and bracket full speed by one 64-machine layer."""
import argparse
import json
import subprocess
import sys
from pathlib import Path

import stress
import stress_report

FULL = 19.9
STEP = 64
MAX_COUNT = stress.MAX_ARRAYS
MODES = {"bamboo": "cache", "paper": "ac", "folia": "ac"}


def optimized(group):
    return {case["server"]: case for case in group["cases"]
            if case["mode"] == MODES[case["server"]]}


def next_count(groups, minimum_peak=128):
    """Do not treat a single noisy round or a missing machine as saturation."""
    data = {g["count"]: optimized(g) for g in groups}
    if any(set(cases) != set(MODES) for cases in data.values()):
        raise ValueError("all three optimized implementations are required at each load")
    for count, cases in data.items():
        for c in cases.values():
            if sorted(r["round"] for r in c["runs"]) != [1, 2, 3]:
                raise ValueError(f'incomplete rounds for {count} {c["server"]}')
    high = max(data)
    if high == 128:
        return 512
    if high < minimum_peak or any(r["tps"] >= FULL for c in data[high].values() for r in c["runs"]):
        if high >= MAX_COUNT:
            raise ValueError("reached the arena limit without saturating all three")
        return min(MAX_COUNT, high + 512)
    counts = sorted(data)
    # Prefer even multiples of two layers near the middle of a large interval.
    candidates = []
    for a, b in zip(counts, counts[1:]):
        if b - a > STEP and any((data[a][s]["median_tps"] >= FULL) !=
                              (data[b][s]["median_tps"] >= FULL) for s in MODES):
            candidates.append((b - a, a, b))
    if not candidates:
        return None
    _, a, b = max(candidates)
    mid = (a + b) // (2 * STEP) * STEP
    if mid % (2 * STEP) and mid - STEP > a:
        mid -= STEP
    return mid


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--results", type=Path, required=True)
    parser.add_argument("--base", type=Path, default=stress_report.bench.REPO / "docs/bench/stress.json")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--bamboo-bin", type=Path, default=stress_report.bench.REPO / "target/dist/bamboo")
    parser.add_argument("--minimum-peak", type=int, default=128,
                        help="continue to at least this load for cross-build comparisons")
    args = parser.parse_args()
    if not 128 <= args.minimum_peak <= MAX_COUNT:
        parser.error(f"--minimum-peak must be between 128 and {MAX_COUNT}")
    base = json.loads(args.base.read_text())
    groups = [g for g in base if g["kind"] == "arrays" and g["count"] == 128]
    if len(groups) != 1:
        raise ValueError("missing 128-array baseline")
    completed = set()
    measured = []
    # The results directory contains only these capacity measurements. Run the
    # normal driver even on resume: it verifies and skips already accepted runs.
    while (count := next_count(groups, args.minimum_peak)) is not None:
        print("capacity: testing", count, flush=True)
        script = Path(__file__).with_name("stress.py")
        subprocess.run([sys.executable, "-u", str(script), "arrays", str(count), "--optimized",
                        "--results", str(args.results), "--bamboo-bin", str(args.bamboo_bin)], check=True)
        completed.add(("arrays", count))
        measured = stress_report.collect(args.results, optimized=True, counts=completed)
        groups = [groups[0], *measured]
    args.out.mkdir(exist_ok=True, parents=True)
    (args.out / "array-limits.json").write_text(json.dumps(measured, indent=2) + "\n")
    stress_report.write_charts(args.out, base, measured)
    print("capacity: complete", sorted(g["count"] for g in groups), flush=True)


if __name__ == "__main__":
    main()
