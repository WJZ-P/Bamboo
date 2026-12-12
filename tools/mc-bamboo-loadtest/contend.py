#!/usr/bin/env python3
"""用固定数量的忙进程包住一轮短基准，单独报告被测命令的抢占次数。
Run a short benchmark under fixed CPU contention and count its involuntary switches.

    contend.py 14 /usr/bin/time -l <benchmark> --ignored --nocapture
"""

import argparse
import os
import resource
import select
import subprocess
import sys
import time


def burn():
    # 父进程关管道即停，父进程异常退出也不会留下干扰负载。
    # EOF also stops the load if the parent exits unexpectedly.
    print("ready", flush=True)
    deadline = time.monotonic() + 60
    while not select.select([sys.stdin], [], [], 0)[0]:
        if time.monotonic() >= deadline:
            sys.exit(1)
        for _ in range(10_000):
            pass


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workers", type=int, choices=range(65), metavar="N")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if not args.command:
        parser.error("missing benchmark command")

    workers = []
    try:
        for _ in range(args.workers):
            workers.append(subprocess.Popen(
                [sys.executable, __file__, "--burn"],
                stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            ))
        for worker in workers:
            if worker.stdout.readline() != b"ready\n":
                raise RuntimeError("load worker failed to start")

        # 回收忙进程之前取差值，排除它们自身的 CPU 和切换。
        # Sample before reaping the burners to exclude their CPU and switches.
        print(f"workers={len(workers)} load={os.getloadavg()}", flush=True)
        before = resource.getrusage(resource.RUSAGE_CHILDREN)
        start = time.monotonic()
        result = subprocess.run(args.command)
        wall = time.monotonic() - start
        after = resource.getrusage(resource.RUSAGE_CHILDREN)
    finally:
        for worker in workers:
            worker.stdin.close()
        for worker in workers:
            worker.wait()

    if any(worker.returncode for worker in workers):
        parser.error("load stopped early, keep each run below 60 seconds")
    cpu = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
    print(f"wall={wall:.6f}s cpu={cpu:.6f}s nivcsw={after.ru_nivcsw - before.ru_nivcsw}")
    return result.returncode


if __name__ == "__main__":
    if sys.argv[1:] == ["--burn"]:
        burn()
    else:
        sys.exit(main())
