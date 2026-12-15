"""顺序运行九轮，打印每轮数据和中位数。 / Run nine trials in order and print samples and medians."""

from pathlib import Path
from statistics import median
import subprocess

root = Path(__file__).resolve().parent
binary = root / "target" / "release" / "bamboo-component-bench"


def measure(round_index):
    print(subprocess.check_output(["uptime"], text=True).strip(), flush=True)
    output = subprocess.check_output([binary, str(round_index)], cwd=root, text=True)
    values = {key: float(value) for key, value in map(str.split, output.splitlines())}
    for mode in ("epoch", "fuel"):
        for work in ("compute8192", "reads256"):
            ratio = values[f"{mode}_{work}_ns"] / values[f"plain_{work}_ns"]
            values[f"{mode}_{work}_pct"] = (ratio - 1) * 100
    return values


if __name__ == "__main__":
    rows = [measure(i) for i in range(9)]
    print(subprocess.check_output(["uptime"], text=True).strip())
    print("metric median", *(f"round{i+1}" for i in range(len(rows))))
    for key in rows[0]:
        samples = [row[key] for row in rows]
        print(key, *(f"{v:.4f}" for v in [median(samples), *samples]))
