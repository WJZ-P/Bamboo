"""Single-chunk zombie crowds and independent observer clocks. See README.md."""
import argparse
import json
import math
import os
import re
from contextlib import contextmanager
from pathlib import Path

import bench


def crowd(count):
    # One 16x16 chunk, a two-block gap below the player's perch.
    commands = [
        "gamerule minecraft:spawn_mobs false",
        "gamerule minecraft:advance_time false",
        "gamerule minecraft:max_entity_cramming 0",
        "time set midnight",
        "fill 16 219 0 31 224 15 glass hollow",
        "fill 17 224 1 30 224 14 air",
        "setblock 24 223 8 stone",
        "tp @s 24.5 224 8.5",
    ]
    for n in range(count):
        x, z = 17 + n % 14, 1 + (n // 14) % 14
        # Supplying NBT skips randomized spawn finalization (babies, jockeys, equipment).
        commands.append(f"summon minecraft:zombie {x}.5 220 {z}.5 "
                        "{PersistenceRequired:1b,IsBaby:0b}")
    commands.append("gamemode survival @s")
    return {
        "commands": commands,
        "census": "execute if entity @e[type=minecraft:zombie,x=16,y=219,z=0,dx=15,dy=6,dz=15]",
    }


def clocks(count):
    commands = ["gamerule minecraft:spawn_mobs false"]
    watch = []
    # Centre on the first spot (24,8). Install both observers last so a
    # running clock never drives a partially built line.
    for i in range(count):
        x = 24 - 80 + 16 * (i % 10)
        z = 8 - 60 + 3 * ((i // 10) % 40)
        y = 220 + 5 * (i // 400)
        commands.extend([
            f"fill {x+2} {y-1} {z} {x+13} {y-1} {z} stone",
            f"fill {x+2} {y} {z} {x+13} {y} {z} redstone_wire[east=side,west=side]",
            f"setblock {x+14} {y} {z} redstone_lamp",
            f"setblock {x+1} {y} {z} observer[facing=west]",
            f"setblock {x} {y} {z} observer[facing=east]",
        ])
        watch.append(f"{x+13},{y},{z}")
    return {"commands": commands, "watch": watch}


CORE_ARRAYS = 40 * 64
# Two pairs of extra rows, staying inside the existing 10-chunk simulation radius.
MAX_ARRAYS = CORE_ARRAYS + 2 * 40 * 16


def arrays(count):
    # Larger fan-out than one straight line. Reproduce the 15x15 dust
    # grid in mc-bamboo-hit-rate, with a real oscillator instead of a lever.
    commands = ["gamerule minecraft:spawn_mobs false"]
    watch = []
    for i in range(count):
        x = 24 - 80 + 20 * (i % 8)
        if i < CORE_ARRAYS:
            z = 8 - 63 + 18 * ((i // 8) % 8)
            layer = i // 64
        else:
            # Keep the first 2,560 circuits in their original positions.
            # Add one row on each side, keeping the same 18-block pitch.
            pair, offset = divmod(i - CORE_ARRAYS, 40 * 16)
            side = -1 if offset % 16 < 8 else 1
            z = 8 + side * (81 + 18 * pair)
            layer = offset // 16
        y = 220 + 5 * layer if layer < 20 else 215 - 5 * (layer - 20)
        commands.extend([
            f"fill {x+2} {y-1} {z-7} {x+16} {y-1} {z+7} stone",
            f"fill {x+2} {y} {z-7} {x+16} {y} {z+7} "
            "redstone_wire[east=side,west=side,north=side,south=side]",
            f"setblock {x+2} {y} {z} repeater[facing=west,delay=1]",
            f"setblock {x+17} {y} {z} redstone_lamp",
            f"setblock {x+1} {y} {z} observer[facing=west]",
            f"setblock {x} {y} {z} observer[facing=east]",
        ])
        watch.append(f"{x+16},{y},{z}")
    return {"commands": commands, "watch": watch}


BUILDERS = {"crowd": crowd, "clocks": clocks, "arrays": arrays}


def scenario(kind, count, pilot):
    extra = BUILDERS[kind](count)
    rate = 24 if kind == "arrays" else 100
    start = 12 + math.ceil(len(extra["commands"]) / rate) + (8 if pilot else 20)
    end = start + (10 if pilot else 60)
    return {
        "kind": "bots", "bots": 1, "pattern": "stand", "layout": "cluster",
        "ramp": 0, "op_at": 2, "spots": "1:1", "spot_at": 4,
        "script_at": 12, "script_rate": rate, "probe": True,
        "duration": end + 4, "window": (start, end), **extra,
    }


@contextmanager
def configuration(directory, server, mode):
    if server == "bamboo":
        path = directory / "bamboo.toml"
    else:
        path = directory / "config/paper-world-defaults.yml"
    if not path.exists():
        raise SystemExit(f"Start {server} once to generate {path} before measuring")
    original = path.read_bytes()
    try:
        if server == "bamboo":
            value = "true" if mode == "cache" else "false"
            text = re.sub(r"(?m)^redstone_cache\s*=.*$", "", original.decode())
            path.write_text(f"redstone_cache = {value}\n" + text)
        else:
            value = "ALTERNATE_CURRENT" if mode == "ac" else "VANILLA"
            bench.set_yaml(path, {("misc", "redstone-implementation"): value})
        yield
    finally:
        path.write_bytes(original)


def failure(run, kind, count):
    error = bench.run_failure(run)
    if error or not run.get("client"):
        return error or "no client report"
    if run.get("stop_secs", 0) >= bench.STOP_TIMEOUT or run.get("exit_code", 0) != 0:
        return "server did not shut down cleanly"
    report = run.get("self_report") or {}
    if (run["server"] == "bamboo" and not run["scenario"].startswith("pilot-")
            and "single_island_tps" not in report and "island_tps_weighted" not in report):
        return "no island TPS in sampling window"
    if kind == "crowd":
        client = run["client"]
        start, end = client["from_secs"], client["to_secs"]
        counts = [(t, n) for t, n in client["entity_counts"] if start - 5 <= t <= end + 5]
        if (not counts or counts[0][0] > start or counts[-1][0] < end
                or any(n != count for t, n in counts)
                or any(b[0] - a[0] > 6 for a, b in zip(counts, counts[1:]))):
            return f"zombie counts: {counts}"
    else:
        watched = run["client"]["watched_changes"]
        # Each pair normally switches its output twice in six game ticks.
        # Reject clocks missing more than ~40% of these updates, even at low TPS.
        seconds = run["client"]["to_secs"] - run["client"]["from_secs"]
        minimum = max(2, math.floor(bench.player_tps(run) * seconds / 5))
        active = sum(n >= minimum for n in watched)
        if len(watched) != count or active != count:
            return f"only {active}/{count} clocks reached {minimum} updates"
    return None


def resource_error(run, kind):
    before = (run.get("machine_before") or {}).get("power")
    after = (run.get("machine_after") or {}).get("power")
    if before and after and before != after:
        return "power source or power mode changed during sampling"
    # Legacy runs recorded only the window mean under the stricter 20% rule.
    noise = run.get("noise_pct")
    window = run.get("window") or {}
    peak = window.get("system_busy_5s_peak_pct")
    limit = 50 if kind != "crowd" and peak is not None else 20
    if noise is None or noise > limit:
        return f"background CPU above {limit}% or missing"
    if peak is not None and peak > 90:
        return f"system busy for five seconds ({peak:.1f}%)"
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=sorted(BUILDERS))
    parser.add_argument("count", type=int)
    parser.add_argument("--pilot", action="store_true")
    parser.add_argument("--optimized", action="store_true",
                        help="only measure Bamboo cache and Java Alternate Current")
    parser.add_argument("--root", default=os.environ.get("BENCH_VS_ROOT", ".deps/bench-vs"))
    parser.add_argument("--results", required=True)
    parser.add_argument("--java-home", default=os.environ.get("JAVA_HOME"))
    parser.add_argument("--bamboo-bin", default=bench.REPO / "target/dist/bamboo")
    parser.add_argument("--servers", default="bamboo,paper,folia")
    parser.add_argument("--rounds", type=int, default=3)
    parser.set_defaults(keep_world=False)
    args = parser.parse_args()
    if not 1 <= args.count <= {"crowd": 10000, "clocks": 8000, "arrays": MAX_ARRAYS}[args.kind]:
        parser.error("count outside the arena limits")
    args.root = Path(args.root).resolve()
    args.results = Path(args.results).resolve()
    args.bamboo_bin = Path(args.bamboo_bin).resolve()
    if args.pilot:
        args.rounds = 1
        bench.LOAD_WAIT_MAX = 0
    servers = args.servers.split(",")
    cases = []
    for server in servers:
        if server not in bench.SERVERS:
            parser.error(server)
        if args.kind == "crowd":
            cases.append((server, "default"))
        elif server == "bamboo":
            cases.append((server, "cache"))
            cases.append((server, "uncached"))
        else:
            cases.extend([(server, "vanilla"), (server, "ac")])
    if args.optimized:
        if args.kind == "crowd":
            parser.error("--optimized applies to redstone scenarios only")
        cases = [(s, m) for s, m in cases if m in ("cache", "ac")]
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    setup = scenario(args.kind, args.count, args.pilot)
    for index in range(1, args.rounds + 1):
        shift = (index - 1) % len(cases)
        for server, mode in cases[shift:] + cases[:shift]:
            name = f"{args.kind}-{args.count}-{mode}"
            if args.pilot:
                name = "pilot-" + name
            bench.SCENARIOS[name] = setup
            folder = args.results / name / server / f"round-{index}"
            done = folder / "result.json"
            if done.exists():
                previous = json.loads(done.read_text())
                if (previous.get("accepted") and not failure(previous, args.kind, args.count)
                        and not resource_error(previous, args.kind)
                        and previous["noise_pct"] <= bench.NOISE_LIMIT):
                    continue
            for attempt in range(1, bench.MAX_ATTEMPTS + 1):
                with configuration(args.root / server, server, mode):
                    run = bench.run_one(args, server, name, index)
                error = failure(run, args.kind, args.count)
                noise = run.get("noise_pct")
                resources = resource_error(run, args.kind)
                accepted = not error and not resources and noise <= bench.NOISE_LIMIT
                run.update(mode=mode, attempt=attempt, error=error,
                           accepted=accepted and not args.pilot)
                done.write_text(json.dumps(run, indent=1))
                print(name, server, "check:", error or resources, "TPS:",
                      bench.player_tps(run) if run.get("client") else None, flush=True)
                if args.pilot or run["accepted"]:
                    break
                with (args.results / "rejected.jsonl").open("a") as log:
                    log.write(json.dumps({"scenario": name, "server": server, "round": index,
                                          "noise_pct": noise, "error": error or resources}) + "\n")
                if error:
                    raise SystemExit(error)
            else:
                raise SystemExit(f"too much noise for {name} {server}")


if __name__ == "__main__":
    main()
