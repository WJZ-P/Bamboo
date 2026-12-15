#!/usr/bin/env python3
"""Bamboo、Paper、Folia 同机性能实测的驱动脚本。

只用 Python 标准库。用法见同目录的 README.md：

    python3 tools/bench-vs/bench.py prepare --root <实测目录>
    python3 tools/bench-vs/bench.py suite   --root <实测目录> --results <结果目录>
    python3 tools/bench-vs/bench.py summarize --results <结果目录> --out docs/bench

脚本从不创建、修改或复制 eula.txt：Paper、Folia 的目录里没有 eula=true 时只提示用户
本人去读、去同意，然后拒绝启动它们。

Same-machine benchmark driver for Bamboo, Paper and Folia, standard library
only. The script never creates, edits or copies eula.txt: without
eula=true in the Paper / Folia directory it asks the user to read and
accept the EULA themselves and refuses to start that server.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]

# 种子、视距等三家一致的 server.properties 键。其余键保持各自的官方缺省。
# The server.properties keys shared by all three; every other key keeps its default.
SEED = "20261116"
PROPERTIES = {
    "server-ip": "127.0.0.1",
    "online-mode": "false",
    "level-name": "world",
    "level-seed": SEED,
    "level-type": "minecraft:normal",
    "view-distance": "10",
    "simulation-distance": "10",
    "max-players": "1000",
    "spawn-protection": "0",
    "difficulty": "normal",
    # 假玩家要飞（跑图）、要悬空等区块（分散场景），三家都用创造模式进服。
    # Bots fly (exploration) and hover while chunks arrive (spread), so all
    # three servers put new players in creative mode.
    "gamemode": "creative",
    # 26.3 的官方缺省是 white-list=true，不关掉假玩家进不来。
    # The 26.3 default is white-list=true; bots could not join otherwise.
    "white-list": "false",
    "enforce-whitelist": "false",
    "enable-rcon": "false",
    "enable-query": "false",
    "management-server-enabled": "false",
}

MOJANG_JAR = {
    "file": "mojang_26.3.jar",
    "url": "https://piston-data.mojang.com/v1/objects/"
    "33680f5f2ac32864d6d7cf5e56a705fdb3e05f4c/server.jar",
    "sha256": "d052f14d7a173734fba553711e5b570162e2f2a313267ee31a21b975a679be64",
}

SERVERS = {
    "bamboo": {"port": 43001},
    "paper": {
        "port": 43002,
        "version": "26.3-277",
        "jar": "paper-26.3-277.jar",
        "url": "https://fill-data.papermc.io/v1/objects/"
        "7b1ede07ecd07adea3b6fa1f6438a4e05c9ad7884306f9f91529e702be66c425/paper-26.3-277.jar",
        "sha256": "7b1ede07ecd07adea3b6fa1f6438a4e05c9ad7884306f9f91529e702be66c425",
    },
    "folia": {
        "port": 43003,
        "version": "26.3-31",
        "jar": "folia-26.3-31.jar",
        "url": "https://fill-data.papermc.io/v1/objects/"
        "c6c4db65d72cad13f3c6b3ebb994298c787db4b71e849ce44153876b349a086e/folia-26.3-31.jar",
        "sha256": "c6c4db65d72cad13f3c6b3ebb994298c787db4b71e849ce44153876b349a086e",
    },
}

# Paper 文档「Aikar's flags」页（docs.papermc.io/paper/aikars-flags，2026-12-13 更新）
# 给的启动参数，原样照抄，堆也用页面上的 10G。只多加一项 GC 日志（同一页说开着无妨），
# 用来读出每次 GC 之后实际占用的堆。
# The flags from Paper's "Aikar's flags" page, verbatim, heap included; the
# only addition is a GC log (the same page says it is harmless) to read the
# heap actually in use after each collection.
JVM_FLAGS = [
    "-Xms10G",
    "-Xmx10G",
    "-XX:+AlwaysPreTouch",
    "-XX:+DisableExplicitGC",
    "-XX:+PerfDisableSharedMem",
    "-XX:+UnlockExperimentalVMOptions",
    "-XX:+UseG1GC",
    "-XX:G1HeapRegionSize=8M",
    "-XX:G1MaxNewSizePercent=40",
    "-XX:G1MixedGCCountTarget=4",
    "-XX:G1MixedGCLiveThresholdPercent=90",
    "-XX:G1NewSizePercent=30",
    "-XX:G1RSetUpdatingPauseTimePercent=5",
    "-XX:G1ReservePercent=20",
    "-XX:InitiatingHeapOccupancyPercent=15",
    "-XX:MaxTenuringThreshold=1",
    "-XX:SurvivorRatio=32",
    "-XX:+UseCompactObjectHeaders",
    "-Dusing.aikars.flags=https://mcflags.emc.gs",
    "-Daikars.new.flags=true",
]

MOBS = ["minecraft:cow", "minecraft:sheep", "minecraft:pig", "minecraft:chicken"]


def spread(bots, duration):
    """多人分散：每 4 人一处、地点之间隔 128 个区块，最后 60 秒是采样窗口。

    隔 64 个区块时 Folia 把相邻地点并成一个区域（区段 16 个区块、空区段半径和合并半径
    各 1 个区段，加上生成用的外圈刚好挨上），试跑里 13 处只有 1 个区域；128 个区块时
    相邻两处之间空出 5 个区段，Folia 的区域和 Bamboo 的岛都各自独立。

    采样窗口要在各处的区块都发完之后（只剩走动时跨区块边界的补发），量的是稳定状态下的
    tick；生成新区块的吞吐归跑图场景。试跑里 50、100 人三家都在 90 秒内发完，200 人时
    Bamboo 到第 213 秒才发完，所以 200 人跑 330 秒。

    Spread: 4 bots per spot, spots 128 chunks apart, the last 60 s sampled.
    At 64 chunks Folia merged neighbouring spots into one region; at 128
    both Folia regions and Bamboo islands stay separate. The window must
    start after every spot's chunks have arrived (only border-crossing
    resends left), so it measures steady ticking; generation throughput is
    the exploration scenario's job. With 200 bots Bamboo took until 213 s,
    hence 330 s.
    """
    ramp = max(5, bots // 10)
    return {
        "kind": "bots",
        "bots": bots,
        "pattern": "wander",
        "layout": "cluster",
        "ramp": ramp,
        "op_at": ramp + 3,
        "spots": "128:4",
        "spot_at": ramp + 8,
        "probe": True,
        "duration": duration,
        "window": (duration - 60, duration),
    }


def entities(count):
    """实体密集：一名站着的假玩家在出生点周围 48×48 格里召唤 count 只四种家畜。"""
    script_at = 6
    rate = 100
    duration = script_at + count // rate + 20 + 60
    return {
        "kind": "bots",
        "bots": 1,
        "pattern": "stand",
        "layout": "cluster",
        "ramp": 0,
        "op_at": 3,
        "mobs": count,
        "script_at": script_at,
        "script_rate": rate,
        "probe": True,
        "duration": duration,
        "window": (duration - 60, duration),
    }


SCENARIOS = {
    "startup-idle": {"kind": "idle"},
    # 跑图：20 人从出生点各朝一个方向以 33 格/秒（鞘翅加烟花）飞。脚下区块没到就原地等，
    # 和原版客户端一样；不等的话机器人会一直飞进没生成的地方，服务端永远追不上，量出来的
    # 是「追不上时丢掉多少」而不是送区块的速度。
    # Exploration: 20 bots fly out from spawn in different directions at 33
    # blocks/s (elytra and rockets) and, like the vanilla client, stand still
    # while the chunk underfoot has not arrived.
    "explore-20": {
        "kind": "bots",
        "bots": 20,
        "pattern": "fly",
        "layout": "spread",
        "wait_for_chunks": True,
        "ramp": 5,
        "duration": 75,
        "window": (15, 75),
    },
    "spread-50": spread(50, 150),
    "spread-100": spread(100, 180),
    "spread-200": spread(200, 330),
    "entities-1000": entities(1000),
    "entities-3000": entities(3000),
}

# 开跑前整机 CPU 忙碌度（iostat 的 us+sy，5 秒平均）要低于这个百分比，否则等。
# 14 核的机器上 20% 约是 2.8 个核；实测这台机器开着桌面程序（浏览器、聊天、窗口服务）
# 什么都不跑时就有 10%–15%。
# Before a run the whole-machine busy share (iostat us+sy over 5 s) must be
# below this percentage; 20% is about 2.8 cores on a 14-core machine, and
# this desktop idles at 10–15% with its usual apps open.
BUSY_LIMIT = float(os.environ.get("BENCH_BUSY_LIMIT", "20"))
LOAD_WAIT_MAX = float(os.environ.get("BENCH_LOAD_WAIT_MAX", "14400"))
# 采样窗口里「别的进程」（整机忙碌减去服务端和假玩家）平均占了超过这个百分比，这一轮作废重跑。
# A run is discarded and repeated when other processes (machine busy share
# minus server and bots) averaged more than this percentage in the window.
NOISE_LIMIT = float(os.environ.get("BENCH_NOISE_LIMIT", "20"))
MAX_ATTEMPTS = int(os.environ.get("BENCH_MAX_ATTEMPTS", "10"))
CORES = int(subprocess.run(["sysctl", "-n", "hw.ncpu"], capture_output=True, text=True).stdout or 1)


# ---------------------------------------------------------------- 准备 / prepare


def sha256(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def fetch(url, path, expected):
    """有就核对，没有就下载再核对；校验不对直接失败。"""
    path = Path(path)
    if path.exists():
        actual = sha256(path)
        if actual != expected:
            sys.exit(f"{path}: SHA-256 {actual} != {expected}")
        return
    print(f"downloading {url}")
    temporary = path.with_suffix(path.suffix + ".part")
    with urllib.request.urlopen(url) as response, open(temporary, "wb") as out:
        shutil.copyfileobj(response, out)
    actual = sha256(temporary)
    if actual != expected:
        temporary.unlink()
        sys.exit(f"{url}: SHA-256 {actual} != {expected}")
    temporary.rename(path)


def eula_accepted(directory):
    path = Path(directory) / "eula.txt"
    if not path.exists():
        return False
    for line in path.read_text(errors="replace").splitlines():
        if line.strip().lower() == "eula=true":
            return True
    return False


def eula_hint(directory):
    return (
        f"{directory}/eula.txt 不存在或不是 eula=true。请你本人阅读 Minecraft EULA"
        " (https://aka.ms/MinecraftEULA)，同意的话自己在这个目录写一行 eula=true；"
        "脚本不会替你写。\n"
        f"{directory}/eula.txt is missing or not eula=true. Read the Minecraft EULA"
        " yourself and, if you agree, write eula=true there; this script never does."
    )


def write_properties(directory, port):
    """只改三家一致的键和端口，文件里其余键原样保留。"""
    path = Path(directory) / "server.properties"
    lines = path.read_text().splitlines() if path.exists() else []
    wanted = dict(PROPERTIES)
    wanted["server-port"] = str(port)
    out = []
    for line in lines:
        key = line.split("=", 1)[0].strip()
        if not line.startswith("#") and key in wanted:
            out.append(f"{key}={wanted.pop(key)}")
        else:
            out.append(line)
    out.extend(f"{key}={value}" for key, value in wanted.items())
    path.write_text("\n".join(out) + "\n")


def prepare(args):
    root = Path(args.root)
    java = Path(args.java_home) / "bin" / "java"
    for name, info in SERVERS.items():
        directory = root / name
        directory.mkdir(parents=True, exist_ok=True)
        write_properties(directory, info["port"])
        if name == "bamboo":
            continue
        fetch(info["url"], directory / info["jar"], info["sha256"])
        (directory / "cache").mkdir(exist_ok=True)
        fetch(MOJANG_JAR["url"], directory / "cache" / MOJANG_JAR["file"], MOJANG_JAR["sha256"])
        if not (directory / "versions").exists():
            # 只打补丁就退出，不启动服务端，也不碰 eula.txt。
            # Patch only and exit: no server start, eula.txt untouched.
            subprocess.run(
                [str(java), "-Dpaperclip.patchonly=true", "-jar", info["jar"]],
                cwd=directory,
                check=True,
            )
        if not eula_accepted(directory):
            print(eula_hint(directory))
    bamboo = REPO / "target" / "dist" / "bamboo"
    if not bamboo.exists():
        print(f"{bamboo} 不存在，先在仓库根目录跑 `cargo dist-server`。")
    loadtest = REPO / "target" / "release" / "bamboo-loadtest"
    if not loadtest.exists():
        print(f"{loadtest} 不存在，先跑 `cargo build --release -p mc-bamboo-loadtest`。")


# ---------------------------------------------------------------- 采样 / sampling


def cpu_seconds(text):
    """`ps -o time=` 的 `[[时:]分:]秒.百分秒` → 秒。"""
    total = 0.0
    for part in text.strip().split(":"):
        total = total * 60 + float(part)
    return total


def footprint(pid):
    """macOS 的物理占用（`phys_footprint`，活动监视器「内存」一栏）和进程至今的峰值，MiB。

    `ps` 的 RSS 不算被压缩、被换出的脏页；这台机器内存紧时 JVM 预先摸过的堆会被压缩，
    RSS 会掉到几十 MiB，所以内存一律以物理占用为准，RSS 只作参考。

    macOS physical footprint and its lifetime peak in MiB. RSS leaves out
    compressed and swapped dirty pages, so it is only kept for reference.
    """
    try:
        out = subprocess.run(
            ["footprint", "-p", str(pid), "--noCategories", "-f", "bytes"],
            capture_output=True, text=True, timeout=20,
        ).stdout
    except subprocess.TimeoutExpired:
        return None
    current = re.search(r"phys_footprint:\s*(\d+) B", out)
    peak = re.search(r"phys_footprint_peak:\s*(\d+) B", out)
    if not current:
        return None
    mib = 1024.0 * 1024.0
    return {"footprint_mib": int(current.group(1)) / mib,
            "footprint_peak_mib": int(peak.group(1)) / mib if peak else None}


class Sampler(threading.Thread):
    """每秒用 ps 读一次服务端（和假玩家进程）的常驻内存和累计 CPU 时间，用 iostat 读整机 CPU。"""

    def __init__(self, pid):
        super().__init__(daemon=True)
        self.pids = {"server": pid}
        self.rows = []
        self.system = []
        self.footprints = []
        self.stopping = threading.Event()
        self.iostat = subprocess.Popen(
            ["iostat", "-w", "1"], stdout=subprocess.PIPE, text=True, bufsize=1
        )
        threading.Thread(target=self._read_iostat, daemon=True).start()
        threading.Thread(target=self._read_footprint, daemon=True).start()

    def _read_footprint(self):
        # 每 5 秒一次，footprint 比 ps 贵。 / Every 5 s; footprint costs more than ps.
        while not self.stopping.is_set():
            began = time.monotonic()
            sample = footprint(self.pids["server"])
            if sample:
                self.footprints.append((time.monotonic(), sample))
            self.stopping.wait(max(0.0, 5.0 - (time.monotonic() - began)))

    def watch(self, role, pid):
        self.pids[role] = pid

    def _read_iostat(self):
        first = True
        for line in self.iostat.stdout:
            fields = line.split()
            if len(fields) < 6 or not all(re.match(r"^[\d.]+$", f) for f in fields):
                continue
            if first:
                first = False  # 第一行是开机以来的平均 / first line is since boot
                continue
            us, sy, idle = (float(v) for v in fields[-6:-3])
            self.system.append((time.monotonic(), us + sy, idle))

    def run(self):
        while not self.stopping.is_set():
            now = time.monotonic()
            pids = {pid: role for role, pid in self.pids.items()}
            try:
                out = subprocess.run(
                    ["ps", "-o", "pid=,rss=,time=", "-p", ",".join(str(p) for p in pids)],
                    capture_output=True,
                    text=True,
                    timeout=5,
                ).stdout
            except subprocess.TimeoutExpired:
                out = ""
            row = {"t": now}
            for line in out.splitlines():
                fields = line.split()
                if len(fields) != 3:
                    continue
                role = pids.get(int(fields[0]))
                if role:
                    row[role] = (int(fields[1]), cpu_seconds(fields[2]))
            if "server" in row:
                self.rows.append(row)
            self.stopping.wait(max(0.0, 1.0 - (time.monotonic() - now)))

    def stop(self):
        self.stopping.set()
        self.iostat.terminate()
        self.join(timeout=5)

    def window(self, start, end, role="server"):
        """`[start, end]` 里的平均 CPU（核）、内存峰值和末值（MiB）。"""
        rows = [r for r in self.rows if role in r and start - 0.6 <= r["t"] <= end + 0.6]
        if len(rows) < 2:
            return None
        first, last = rows[0], rows[-1]
        span = last["t"] - first["t"]
        cpu = (last[role][1] - first[role][1]) / span if span > 0 else 0.0
        rss = [r[role][0] / 1024.0 for r in rows]
        system = [busy for (t, busy, _) in self.system if start <= t <= end]
        prints = [f for (t, f) in self.footprints if start - 2.5 <= t <= end + 2.5]
        memory = {}
        if prints and role == "server":
            memory = {
                "footprint_mib_end": prints[-1]["footprint_mib"],
                "footprint_mib_peak": max(f["footprint_mib"] for f in prints),
                "footprint_mib_mean": statistics.mean(f["footprint_mib"] for f in prints),
                "footprint_lifetime_peak_mib": prints[-1]["footprint_peak_mib"],
            }
        return {
            **memory,
            "cpu_cores": cpu,
            "rss_mib_peak": max(rss),
            "rss_mib_end": rss[-1],
            "rss_mib_mean": statistics.mean(rss),
            "span_secs": span,
            "system_busy_pct": statistics.mean(system) if system else None,
        }

    def series(self, start, end, origin):
        """窗口里逐秒的 CPU（核）和内存（MiB），时间从 origin 算。"""
        rows = [r for r in self.rows if start - 1.5 <= r["t"] <= end + 0.6]
        out = []
        for previous, row in zip(rows, rows[1:]):
            span = row["t"] - previous["t"]
            entry = {"t": round(row["t"] - origin, 1)}
            for role in ("server", "bots"):
                if role in row and role in previous and span > 0:
                    entry[f"{role}_cpu"] = round((row[role][1] - previous[role][1]) / span, 3)
                    entry[f"{role}_rss_mib"] = round(row[role][0] / 1024.0, 1)
            out.append(entry)
        return out


# ---------------------------------------------------------------- 服务端进程 / server process


class Server:
    def __init__(self, name, root, run_dir, java_home, bamboo_bin):
        self.name = name
        self.java_home = java_home
        self.directory = Path(root) / name
        self.port = SERVERS[name]["port"]
        self.run_dir = Path(run_dir)
        self.lines = []
        self.lock = threading.Lock()
        env = dict(os.environ)
        if name == "bamboo":
            # 剖析器本来就一直在累计，这里只是让它每 10 秒打一份报告，给 MSPT 用。
            # The profiler always accumulates; this only prints a report every 10 s.
            env["BAMBOO_PROFILE"] = "10"
            command = [str(bamboo_bin), "--server-dir", str(self.directory)]
        else:
            if not eula_accepted(self.directory):
                sys.exit(eula_hint(self.directory))
            java = Path(java_home) / "bin" / "java"
            gc_log = self.run_dir / "gc.log"
            command = (
                [str(java)]
                + JVM_FLAGS
                + [f"-Xlog:gc:file={gc_log}:uptime", "-jar", SERVERS[name]["jar"], "--nogui"]
            )
            env["JAVA_HOME"] = str(java_home)
        self.log = open(self.run_dir / "server.log", "w")
        self.started_unix = time.time()
        self.started = time.monotonic()
        self.process = subprocess.Popen(
            command,
            cwd=self.directory,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
            env=env,
        )
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.process.stdout:
            now = time.monotonic()
            with self.lock:
                self.lines.append((now, line.rstrip("\n")))
            self.log.write(f"{now - self.started:9.3f} {line}")
            self.log.flush()

    def command(self, line):
        if self.process.poll() is None:
            self.process.stdin.write(line + "\n")
            self.process.stdin.flush()

    def lines_between(self, start, end):
        with self.lock:
            return [text for (t, text) in self.lines if start <= t <= end]

    def timed_lines_between(self, start, end):
        with self.lock:
            return [(t, text) for (t, text) in self.lines if start <= t <= end]

    def stop(self, timeout=300):
        began = time.monotonic()
        self.command("stop")
        try:
            self.process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self.process.terminate()
            try:
                self.process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        self.log.close()
        return time.monotonic() - began


def clean_world(directory):
    """删掉世界和上一轮的名单缓存。eula.txt、配置文件、jar 一律不动。"""
    directory = Path(directory)
    for path in directory.iterdir():
        if path.name == "eula.txt":
            continue
        if path.is_dir() and path.name.startswith("world"):
            shutil.rmtree(path)
        elif path.name in ("ops.json", "usercache.json"):
            path.unlink()


def loadavg():
    text = subprocess.run(["sysctl", "-n", "vm.loadavg"], capture_output=True, text=True).stdout
    return [float(v) for v in text.strip(" {}\n").split()[:3]]


def machine_busy(seconds=5):
    """整机 CPU 忙碌度：iostat 逐秒的 us+sy 取平均（去掉开机以来那一行）。"""
    out = subprocess.run(
        ["iostat", "-w", "1", "-c", str(seconds + 1)], capture_output=True, text=True
    ).stdout
    busy = []
    for line in out.splitlines():
        fields = line.split()
        if len(fields) >= 6 and all(re.match(r"^[\d.]+$", f) for f in fields):
            busy.append(float(fields[-6]) + float(fields[-5]))
    return statistics.mean(busy[1:]) if len(busy) > 1 else 100.0


def wait_quiet(log):
    """等到整机连续 3 次（15 秒）都低于 BUSY_LIMIT；别的任务时断时续时，一次低谷不算数。"""
    began = time.monotonic()
    quiet = 0
    while True:
        busy = machine_busy()
        quiet = quiet + 1 if busy < BUSY_LIMIT else 0
        if quiet >= 3 or time.monotonic() - began > LOAD_WAIT_MAX:
            break
        if not quiet:
            log(f"machine {busy:.1f}% busy >= {BUSY_LIMIT}%, waiting")
            time.sleep(15)
    top = subprocess.run(
        ["ps", "-A", "-r", "-o", "pcpu=,comm="], capture_output=True, text=True
    ).stdout.splitlines()[:6]
    return {
        "busy_pct": busy,
        "loadavg": loadavg(),
        "waited_secs": time.monotonic() - began,
        "top": [line.strip()[:120] for line in top],
    }


def loadtest_bin():
    return REPO / "target" / "release" / "bamboo-loadtest"


def wait_join(server, timeout=600):
    out = subprocess.run(
        [
            str(loadtest_bin()),
            "wait-join",
            "--addr",
            f"127.0.0.1:{server.port}",
            "--name",
            "Probe",
            "--timeout",
            str(timeout),
            "--client-view-distance",
            PROPERTIES["view-distance"],
        ],
        capture_output=True,
        text=True,
    )
    for line in out.stdout.splitlines():
        if line.startswith("{"):
            return json.loads(line), time.monotonic()
    raise RuntimeError(f"wait-join failed: {out.stdout[-500:]} {out.stderr[-2000:]}")


# ---------------------------------------------------------------- 服务端自报 / self reports


def gc_heap(path, start_uptime, end_uptime):
    """GC 日志里窗口内每次 GC 之后的堆占用（MiB）：均值和最大值。"""
    after = []
    try:
        text = Path(path).read_text(errors="replace")
    except OSError:
        return None
    for line in text.splitlines():
        match = re.match(r"\[([\d.]+)s\].*?(\d+)M->(\d+)M\((\d+)M\)", line)
        if match:
            uptime = float(match.group(1))
            if start_uptime <= uptime <= end_uptime:
                after.append(int(match.group(3)))
    if not after:
        return None
    return {"gc_count": len(after), "heap_after_gc_mib_mean": statistics.mean(after),
            "heap_after_gc_mib_max": max(after)}


def java_heap(pid, java_home):
    """`jcmd <pid> GC.heap_info` 里 G1 堆的已用量（含还没回收的垃圾），MiB。"""
    jcmd = Path(java_home) / "bin" / "jcmd"
    try:
        out = subprocess.run([str(jcmd), str(pid), "GC.heap_info"], capture_output=True,
                             text=True, timeout=30).stdout
    except subprocess.TimeoutExpired:
        return None
    match = re.search(r"garbage-first heap\s+total reserved (\d+)K, committed (\d+)K, used (\d+)K", out)
    if not match:
        return None
    return {"heap_committed_mib": int(match.group(2)) / 1024.0,
            "heap_used_mib": int(match.group(3)) / 1024.0}


# 诊断用的穷人剖析器：窗口里隔一段时间 `jcmd Thread.print` 一次，数主线程的栈里出现过哪些方法。
# 每次都要进安全点，会拖慢服务端一点，所以只在单独的诊断轮次里开，主结果和补充对比都不用。
# A poor man's profiler for diagnostic runs only: `jcmd Thread.print` every
# so often inside the window, counting which methods appear on the main
# thread's stack. Each dump takes a safepoint, so it is never used for the
# reported runs.
STACK_THREADS = {"paper": '"Server thread"'}


def sample_stacks(pid, java_home, thread, count, span, sink):
    jcmd = Path(java_home) / "bin" / "jcmd"
    inclusive, leaf, taken = {}, {}, 0
    for index in range(count):
        began = time.monotonic()
        try:
            out = subprocess.run([str(jcmd), str(pid), "Thread.print"], capture_output=True,
                                 text=True, timeout=30).stdout
        except subprocess.TimeoutExpired:
            out = ""
        frames, inside = [], False
        for line in out.splitlines():
            if line.startswith(thread):
                inside = True
            elif inside and not line.strip():
                break
            elif inside and line.startswith("\tat "):
                frames.append(line[4:].split("(", 1)[0])
        if frames:
            taken += 1
            for frame in set(frames):
                inclusive[frame] = inclusive.get(frame, 0) + 1
            leaf[frames[0]] = leaf.get(frames[0], 0) + 1
        time.sleep(max(0.0, span / count - (time.monotonic() - began)))
    top = sorted(inclusive.items(), key=lambda item: -item[1])
    sink.update({
        "thread": thread.strip('"'),
        "samples": taken,
        "inclusive_top": [[frame, n] for frame, n in top if not frame.startswith("java.")][:40],
        "leaf_top": sorted(([f, n] for f, n in leaf.items()), key=lambda item: -item[1])[:20],
    })


def bamboo_profile(lines):
    """Bamboo 剖析报告（每 10 秒一份）：主控的 `tick_total` 和每个岛一行的刻数、刻率、忙碌时间。

    传进来的只该是整份落在采样窗口里的报告（见 `bamboo_window_lines`）。`set_time` 由主控
    发出，分离的岛落后了客户端也量不出来，所以岛的刻率要从这里读：按岛上玩家数加权的平均
    刻率，和有玩家的岛里平均刻率最低的那个。

    Bamboo's profile reports (one per 10 s): the master's `tick_total` and one
    line per island with its ticks, tick rate and busy time. Only reports
    lying wholly inside the window should be passed (see
    `bamboo_window_lines`). `set_time` comes from the master, so a lagging
    detached island is invisible to the client; island rates come from here:
    the player-weighted mean, and the lowest per-island mean among islands
    with players.
    """
    reports = []
    for line in lines:
        match = re.search(
            r"tick_total\s+samples=(\d+)\s+mean=\s*([\d.]+)\s+p50=\s*([\d.]+)\s+p95=\s*([\d.]+)"
            r"\s+p99=\s*([\d.]+)\s+max=\s*([\d.]+)",
            line,
        )
        if match:
            count, mean, p50, p95, p99, top = match.groups()
            reports.append(
                {"count": int(count), "mean": float(mean), "p50": float(p50),
                 "p99": float(p99), "max": float(top)}
            )
    if not reports:
        return None
    total = sum(r["count"] for r in reports)
    islands = []
    for line in lines:
        match = re.search(
            r"island (\d+)\s+chunks=(\d+) players=(\d+) entities=(\d+) ticks=(\d+) "
            r"tps=([\d.]+) busy mean=([\d.]+) p50=([\d.]+) p99=([\d.]+) max=([\d.]+)",
            line,
        )
        if match:
            values = match.groups()
            islands.append({"id": int(values[0]), "players": int(values[2]),
                            "entities": int(values[3]), "ticks": int(values[4]),
                            "tps": float(values[5]), "busy_mean": float(values[6]),
                            "busy_p99": float(values[8]), "busy_max": float(values[9])})
    out = {
        "source": "BAMBOO_PROFILE tick_total (master) and per-island lines",
        "reports": len(reports),
        "mspt_mean": sum(r["mean"] * r["count"] for r in reports) / total if total else None,
        "mspt_p99_max": max(r["p99"] for r in reports),
        "mspt_max": max(r["max"] for r in reports),
    }
    peopled = [i for i in islands if i["players"] > 0]
    if islands:
        ticks = sum(i["ticks"] for i in islands)
        out.update({
            "island_lines": len(islands),
            "island_busy_mean": sum(i["busy_mean"] * i["ticks"] for i in islands) / ticks
            if ticks else None,
            "island_busy_mean_worst": max(i["busy_mean"] for i in islands),
            "island_busy_p99_worst": max(i["busy_p99"] for i in islands),
            "island_tps_min": min(i["tps"] for i in islands),
        })
    if peopled:
        players = sum(i["players"] for i in peopled)
        by_island = {}
        for island in peopled:
            by_island.setdefault(island["id"], []).append(island["tps"])
        out.update({
            "islands_with_players": len(by_island),
            "island_tps_weighted": sum(i["tps"] * i["players"] for i in peopled) / players,
            "island_tps_worst": min(sum(v) / len(v) for v in by_island.values()),
        })
    return out


def bamboo_window_lines(server, start, end):
    """整份落在 [start, end] 里的剖析报告的行：报告在打印前 10 秒内统计。"""
    return [text for (t, text) in server.timed_lines_between(start + 9.5, end + 1.0)]


def paper_report(lines):
    keep = []
    for index, line in enumerate(lines):
        if "Server tick times" in line or "TPS from last" in line:
            keep.extend(lines[index:index + 2])
    out = {"source": "/mspt and /tps console", "raw": keep[:6]}
    for index, line in enumerate(lines):
        if "Server tick times" in line and index + 1 < len(lines):
            triples = re.findall(r"([\d.]+)/([\d.]+)/([\d.]+)", lines[index + 1])
            if len(triples) >= 3:
                avg5, avg10, avg60 = (float(t[0]) for t in triples[:3])
                out.update({"mspt_avg_5s": avg5, "mspt_avg_10s": avg10, "mspt_avg_1m": avg60,
                            "mspt_max_1m": float(triples[2][2])})
        match = re.search(r"TPS from last 1m, 5m, 15m:\s*\*?([\d.]+)", line)
        if match:
            out["tps_1m"] = float(match.group(1))
    return out


def folia_report(lines):
    start = next((i for i, line in enumerate(lines) if "Server Health Report" in line), 0)
    out = {"source": "/tps console (per region)", "raw": lines[start:start + 14]}
    patterns = {
        "lowest_region_tps": r"Lowest Region TPS:\s*([\d.]+)",
        "median_region_tps": r"Median Region TPS:\s*([\d.]+)",
        "highest_region_tps": r"Highest Region TPS:\s*([\d.]+)",
        "regions": r"Total regions:\s*(\d+)",
        "utilisation_pct": r"Utili[sz]ation:\s*([\d.]+)%",
    }
    for line in lines:
        for key, pattern in patterns.items():
            match = re.search(pattern, line)
            if match:
                out[key] = float(match.group(1))
    return out


# ---------------------------------------------------------------- 一轮 / one run


def summon_script(count, path):
    """在假玩家周围 48×48 格里按网格召唤四种家畜，落在最高的挡路方块上。"""
    side = 1
    while side * side < count:
        side += 1
    step = 48.0 / side
    lines = []
    for k in range(count):
        dx = -24.0 + step * (k % side) + step / 2
        dz = -24.0 + step * (k // side) + step / 2
        mob = MOBS[k % len(MOBS)]
        lines.append(
            f"execute at @s positioned ~{dx:.2f} 0 ~{dz:.2f} positioned over "
            f"motion_blocking_no_leaves run summon {mob}"
        )
    Path(path).write_text("\n".join(lines) + "\n")


def matched_threads(server_name):
    """补充对比：Paper / Folia 的线程数对齐 Bamboo 开箱的值。

    区块工作线程 = 逻辑核数 − 1（Bamboo 的 chunk_worker_threads 自动值），Folia 的 tick 线程
    = 逻辑核数的一半、2 到 8（Bamboo 的 island_threads 自动值）。主结果一律开箱，不用这个。

    Supplementary only: Paper / Folia thread counts set to Bamboo's
    out-of-the-box values (chunk workers = logical cores − 1, Folia tick
    threads = half the cores, 2 to 8). The main results never use it.
    """
    values = {("chunk-system", "worker-threads"): max(1, CORES - 1)}
    if server_name == "folia":
        values[("threaded-regions", "threads")] = min(8, max(2, CORES // 2))
    return values


def set_yaml(path, values):
    """改 paper-global.yml 里第二层的几个键（只认两格缩进的「键: 值」）。"""
    lines = path.read_text().splitlines(keepends=True)
    section, done = None, set()
    for index, line in enumerate(lines):
        if line[:1].isalpha():
            section = line.split(":", 1)[0]
            continue
        if not line.startswith("  ") or line.startswith("   "):
            continue
        key = line.strip().split(":", 1)[0]
        if (section, key) in values:
            lines[index] = f"  {key}: {values[(section, key)]}\n"
            done.add((section, key))
    missing = set(values) - done
    if missing:
        raise RuntimeError(f"{path}: keys not found {sorted(missing)}")
    path.write_text("".join(lines))


def restore_config(directory):
    config = directory / "config" / "paper-global.yml"
    backup = config.with_name("paper-global.yml.bench-orig")
    if backup.exists():
        shutil.copy2(backup, config)
        backup.unlink()


def run_one(args, server_name, scenario_name, round_index):
    scenario = SCENARIOS[scenario_name]
    root = Path(args.root)
    run_dir = Path(args.results) / scenario_name / server_name / f"round-{round_index}"
    if run_dir.exists():
        shutil.rmtree(run_dir)
    run_dir.mkdir(parents=True)

    def log(text):
        line = f"[{time.strftime('%H:%M:%S')}] {server_name} {scenario_name} r{round_index}: {text}"
        print(line, flush=True)
        with open(run_dir / "driver.log", "a") as handle:
            handle.write(line + "\n")

    directory = root / server_name
    clean_world(directory)
    write_properties(directory, SERVERS[server_name]["port"])
    # 上一次补充对比中途退出留下的改动，先还原。
    # Undo a supplementary run that stopped half way.
    restore_config(directory)
    matched = None
    if getattr(args, "matched_threads", False) and server_name != "bamboo":
        config = directory / "config" / "paper-global.yml"
        shutil.copy2(config, config.with_name("paper-global.yml.bench-orig"))
        values = matched_threads(server_name)
        set_yaml(config, values)
        matched = {f"{section}.{key}": value for (section, key), value in values.items()}
        log(f"matched threads {matched}")
    machine_before = wait_quiet(log)
    log(f"machine {machine_before['busy_pct']:.1f}% busy, load {machine_before['loadavg']}")
    try:
        server = Server(server_name, root, run_dir, args.java_home, args.bamboo_bin)
    except BaseException:
        restore_config(directory)
        raise
    sampler = Sampler(server.process.pid)
    sampler.start()
    result = {
        "server": server_name,
        "scenario": scenario_name,
        "round": round_index,
        "machine_before": machine_before,
    }
    if matched:
        result["matched_threads"] = matched
    try:
        join, joined_at = wait_join(server)
        startup = {
            "join_secs": (join["position_unix_ms"] / 1000.0) - server.started_unix,
            "first_chunk_secs": (join["chunk_unix_ms"] / 1000.0) - server.started_unix,
            "attempts": join["attempts"],
        }
        at_join = footprint(server.process.pid)
        if at_join:
            startup["footprint_mib_at_join"] = at_join["footprint_mib"]
            startup["footprint_peak_mib_at_join"] = at_join["footprint_peak_mib"]
        rows = [r for r in sampler.rows if r["t"] <= joined_at + 0.6]
        if rows:
            startup["rss_mib_at_join"] = rows[-1]["server"][0] / 1024.0
            startup["cpu_secs_to_join"] = rows[-1]["server"][1]
        result["startup"] = startup
        log(f"joinable after {startup['join_secs']:.2f}s")
        if scenario["kind"] == "idle":
            run_idle(server, sampler, result, joined_at, log)
        else:
            run_bots(args, server, sampler, scenario, result, run_dir, log)
    finally:
        result["stop_secs"] = server.stop()
        sampler.stop()
        restore_config(directory)
        result["machine_after"] = {"loadavg": loadavg()}
        (run_dir / "result.json").write_text(json.dumps(result, indent=1))
        if not args.keep_world:
            clean_world(directory)
    log("done")
    return result


def noise(server_window, bots_window=None):
    """窗口里别的进程占整机的百分比：iostat 的忙碌度减去服务端和假玩家。"""
    if not server_window or server_window.get("system_busy_pct") is None:
        return None
    ours = server_window["cpu_cores"] + ((bots_window or {}).get("cpu_cores") or 0.0)
    return server_window["system_busy_pct"] - 100.0 * ours / CORES


def run_idle(server, sampler, result, joined_at, log):
    # 探针一断开，0 人在线；官方缺省 pause-when-empty-seconds=60，60 秒后暂停 tick。
    # The probe has left; with the default pause-when-empty-seconds=60 the
    # server stops ticking 60 s later.
    windows = {"idle": (joined_at + 0.5, joined_at + 60.5),
               "idle_paused": (joined_at + 70.5, joined_at + 130.5)}
    time.sleep(max(0.0, windows["idle"][1] - time.monotonic()))
    if server.name != "bamboo":
        result["idle_heap"] = java_heap(server.process.pid, server.java_home)
    time.sleep(max(0.0, windows["idle_paused"][1] + 1.0 - time.monotonic()))
    for key, (start, end) in windows.items():
        result[key] = sampler.window(start, end)
        result[key + "_series"] = sampler.series(start, end, joined_at)
        if server.name != "bamboo":
            uptime = lambda t: t - server.started  # noqa: E731
            result[key + "_gc"] = gc_heap(server.run_dir / "gc.log", uptime(start), uptime(end))
        else:
            result[key + "_profile"] = bamboo_profile(server.lines_between(start, end + 10))
    startup_window = sampler.window(server.started, joined_at)
    result["startup_window"] = startup_window
    result["noise_pct"] = max(
        (n for n in (noise(startup_window), noise(result["idle"]), noise(result["idle_paused"]))
         if n is not None),
        default=None,
    )
    log(f"idle cpu {result['idle']['cpu_cores']:.3f} cores,"
        f" footprint {result['idle'].get('footprint_mib_end', 0):.0f} MiB,"
        f" noise {result['noise_pct']}")


def run_bots(args, server, sampler, scenario, result, run_dir, log):
    bots = scenario["bots"]
    window = scenario["window"]
    command = [
        str(loadtest_bin()),
        "--addr", f"127.0.0.1:{server.port}",
        "--bots", str(bots),
        "--pattern", scenario["pattern"],
        "--layout", scenario["layout"],
        "--duration", str(scenario["duration"]),
        "--ramp", str(scenario["ramp"]),
        "--client-view-distance", PROPERTIES["view-distance"],
        "--window", f"{window[0]},{window[1]}",
        "--json", str(run_dir / "client.json"),
    ]
    if scenario.get("spots"):
        command += ["--spots", scenario["spots"], "--spot-y", "200",
                    "--spot-at", str(scenario["spot_at"])]
    if scenario.get("probe"):
        command += ["--probe-command", "seed", "--probe-token", SEED, "--probe-every", "5"]
    if scenario.get("wait_for_chunks"):
        command.append("--wait-for-chunks")
    if scenario.get("mobs"):
        script = run_dir / "summon.txt"
        summon_script(scenario["mobs"], script)
        command += ["--script", str(script), "--script-rate", str(scenario["script_rate"]),
                    "--script-at", str(scenario["script_at"])]
    client_log = open(run_dir / "client.txt", "w")
    began = time.monotonic()
    client = subprocess.Popen(command, stdout=client_log, stderr=subprocess.STDOUT)
    # 客户端起跑时服务端已经跑了多久，server.log 每行前面的秒数和它对得上。
    # Server uptime when the client starts, matching the seconds in server.log.
    result["client_began_uptime"] = began - server.started
    sampler.watch("bots", client.pid)
    events = []
    if scenario.get("op_at") is not None:
        events.append((scenario["op_at"], "op"))
    events.append((window[1] - 2.0, "report"))
    stacks = {}
    if getattr(args, "stack_samples", 0) and server.name in STACK_THREADS:
        events.append((window[0], "stacks"))
    if scenario.get("mobs"):
        events.append((window[1] - 1.0, "count"))
    for at, what in sorted(events):
        time.sleep(max(0.0, began + at - time.monotonic()))
        if what == "stacks":
            threading.Thread(target=sample_stacks, daemon=True, args=(
                server.process.pid, server.java_home, STACK_THREADS[server.name],
                args.stack_samples, window[1] - window[0] - 4.0, stacks)).start()
            log(f"sampling {args.stack_samples} stacks")
        elif what == "op":
            for index in range(bots):
                server.command(f"op Bot{index:04d}")
            log(f"opped {bots} bots")
        elif what == "report":
            result["report_at"] = time.monotonic()
            if server.name == "paper":
                server.command("mspt")
                server.command("tps")
            elif server.name == "folia":
                server.command("tps")
        elif what == "count":
            for mob in MOBS:
                server.command(f"execute if entity @e[type={mob}]")
    if server.name != "bamboo":
        time.sleep(max(0.0, began + window[1] - 0.5 - time.monotonic()))
        result["heap"] = java_heap(server.process.pid, server.java_home)
    client.wait(timeout=scenario["duration"] + 300)
    if stacks:
        result["stack_samples"] = stacks
    client_log.close()
    start, end = began + window[0], began + window[1]
    result["window"] = sampler.window(start, end)
    result["bots_window"] = sampler.window(start, end, role="bots")
    result["series"] = sampler.series(start, end, began)
    try:
        report = json.loads((run_dir / "client.json").read_text())
    except (OSError, ValueError):
        report = {}
    result["client"] = report.get("window")
    result["client_summary"] = {
        key: report.get(key) for key in ("bots", "connected", "drops", "login_failures")
    }
    result["client_seconds"] = [
        {key: second.get(key) for key in ("chunks_in", "set_times", "set_time_us", "game_ticks")}
        for second in report.get("seconds", [])
    ]
    time.sleep(3.0)
    after = server.lines_between(result.get("report_at", end) - 0.5, time.monotonic())
    if server.name == "paper":
        result["self_report"] = paper_report(after)
    elif server.name == "folia":
        result["self_report"] = folia_report(after)
    else:
        result["self_report"] = bamboo_profile(bamboo_window_lines(server, start, end))
    if scenario.get("mobs"):
        counts = {}
        for line in after:
            match = re.search(r"Test passed[.,] [Cc]ount: (\d+)", line)
            if match:
                counts.setdefault("passed", []).append(int(match.group(1)))
        result["mob_counts"] = counts
    if server.name != "bamboo":
        result["gc"] = gc_heap(server.run_dir / "gc.log", start - server.started, end - server.started)
    result["noise_pct"] = noise(result["window"], result["bots_window"])
    client_window = result.get("client") or {}
    log(f"noise {result['noise_pct']}")
    log(
        "tps {:.2f} cpu {:.2f} cores footprint {:.0f} MiB chunks/s {:.0f}".format(
            client_window.get("tps_packets", 0.0),
            (result["window"] or {}).get("cpu_cores", 0.0),
            (result["window"] or {}).get("footprint_mib_peak", 0.0),
            client_window.get("chunks_per_sec", 0.0),
        )
    )


def suite(args):
    servers = args.servers.split(",")
    scenarios = args.scenarios.split(",")
    for scenario in scenarios:
        if scenario not in SCENARIOS:
            sys.exit(f"unknown scenario {scenario}")
    for server in servers:
        if server != "bamboo" and not eula_accepted(Path(args.root) / server):
            sys.exit(eula_hint(Path(args.root) / server))
    rounds = range(args.first_round, args.first_round + args.rounds)
    for round_index in rounds:
        for scenario in scenarios:
            # 每轮把三家的先后顺序转一格，免得谁总在机器最凉 / 最热的时候跑。
            # Rotate the order every round so nobody always runs first.
            shift = (round_index - 1) % len(servers)
            order = servers[shift:] + servers[:shift]
            for server in order:
                done = Path(args.results) / scenario / server / f"round-{round_index}" / "result.json"
                if args.resume and done.exists():
                    continue
                for attempt in range(1, MAX_ATTEMPTS + 1):
                    result = run_one(args, server, scenario, round_index)
                    level = result.get("noise_pct")
                    if level is None or level <= NOISE_LIMIT or attempt == MAX_ATTEMPTS:
                        result["attempt"] = attempt
                        done.write_text(json.dumps(result, indent=1))
                        break
                    # 作废的这一轮也留个记录，报告里照实写。
                    # Keep a record of the discarded run for the report.
                    with open(Path(args.results) / "rejected.jsonl", "a") as handle:
                        handle.write(json.dumps({
                            "server": server, "scenario": scenario, "round": round_index,
                            "attempt": attempt, "noise_pct": level,
                            "at": time.strftime("%Y-%m-%d %H:%M:%S"),
                        }) + "\n")


# ---------------------------------------------------------------- 汇总 / summary

METRICS = {
    "startup-idle": [
        ("join_secs", "冷启动到能进服", "Cold start to joinable", "s", "lower",
         lambda r: r["startup"]["join_secs"]),
        ("memory_at_join", "能进服时的内存（物理占用）", "Memory when joinable (physical footprint)",
         "MiB", "lower", lambda r: r["startup"].get("footprint_mib_at_join")),
        ("idle_cpu", "空载 60 秒 CPU", "Idle CPU over 60 s", "% of one core", "lower",
         lambda r: r["idle"]["cpu_cores"] * 100),
        ("idle_memory", "空载 60 秒后的内存（物理占用）", "Memory after 60 s idle (physical footprint)",
         "MiB", "lower", lambda r: r["idle"]["footprint_mib_end"]),
        ("paused_cpu", "空服 70–130 秒的 CPU（只有 Bamboo 开箱会暂停 tick）",
         "CPU 70–130 s after emptying (only Bamboo pauses ticking out of the box)",
         "% of one core", "lower", lambda r: r["idle_paused"]["cpu_cores"] * 100),
    ],
}

def measured(value, samples):
    """样本数是 0 时没有这个值（返回 None），不能写成 0。"""
    return value if samples else None


def player_tps(run):
    """玩家看到的 TPS。Bamboo 的 `set_time` 由主控发，量不出分离岛落后，所以取客户端值和
    按玩家加权的岛刻率里低的那个；Paper / Folia 直接用客户端值。"""
    client = run["client"]
    value = measured(client["tps_packets"], client["tick_intervals"])
    report = run.get("self_report") or {}
    if run["server"] == "bamboo" and value is not None and report.get("island_tps_weighted"):
        value = min(value, report["island_tps_weighted"])
    return value


def slowest_tps(run):
    """最慢一名玩家看到的 TPS。Bamboo 同样取客户端值和最慢那个有人的岛里低的那个。"""
    client = run["client"]
    value = measured(client["bot_tps_min"], client["bots_with_ticks"])
    report = run.get("self_report") or {}
    if run["server"] == "bamboo" and value is not None and report.get("island_tps_worst"):
        value = min(value, report["island_tps_worst"])
    return value


BOT_METRICS = [
    ("tps", "TPS（玩家看到的）", "TPS (as players see it)", "tick/s", "higher", player_tps),
    ("cpu", "服务端 CPU", "Server CPU", "% of one core", "lower",
     lambda r: r["window"]["cpu_cores"] * 100),
    ("memory", "内存（物理占用，窗口内峰值）", "Memory (physical footprint, window peak)", "MiB",
     "lower", lambda r: r["window"]["footprint_mib_peak"]),
]
EXPLORE_METRICS = [
    ("chunks_per_sec", "每秒送达区块", "Chunks delivered per second", "chunk/s", "higher",
     lambda r: r["client"]["chunks_per_sec"]),
    ("chunk_wait", "等区块停在原地的时间占比", "Share of time stuck waiting for chunks", "%",
     "lower", lambda r: measured(r["client"]["chunk_wait_pct"],
                                 r["client"]["moves"] + r["client"]["chunk_waits"])),
    ("chunks_per_core", "每个核每秒送达区块", "Chunks delivered per second per core",
     "chunk/s", "higher", lambda r: r["client"]["chunks_per_sec"] / r["window"]["cpu_cores"]),
] + BOT_METRICS
SPREAD_METRICS = BOT_METRICS + [
    ("tps_worst_bot", "最慢一名玩家看到的 TPS", "TPS seen by the slowest bot", "tick/s", "higher",
     slowest_tps),
    ("rtt_p99", "网络层往返 p99（ping/pong）", "Network round trip p99 (ping/pong)", "ms",
     "lower", lambda r: measured(r["client"]["rtt_p99_ms"], r["client"]["rtt_samples"])),
    ("command_rtt_p99", "命令往返 p99（经主线程）", "Command round trip p99 (via tick thread)",
     "ms", "lower",
     lambda r: measured(r["client"]["command_rtt_p99_ms"], r["client"]["command_samples"])),
]

TITLES = {
    "startup-idle": ("启动和空载", "Startup and idle"),
    "explore-20": ("20 名玩家飞行跑图", "20 players exploring by air"),
    "spread-50": ("50 名玩家分散走动", "50 players spread out"),
    "spread-100": ("100 名玩家分散走动", "100 players spread out"),
    "spread-200": ("200 名玩家分散走动", "200 players spread out"),
    "entities-1000": ("出生点附近 1000 只家畜", "1000 farm animals near spawn"),
    "entities-3000": ("出生点附近 3000 只家畜", "3000 farm animals near spawn"),
}

# 各场景的做法和要留意的地方，进 results.json 的 notes_zh / notes_en。结论另写在
# docs/benchmarks.md，这里只写方法。
# How each scenario is run and what to keep in mind, for notes_zh / notes_en
# in results.json. Conclusions live in docs/benchmarks.md; this is method only.
NOTES = {
    "startup-idle": (
        "冷启动：删掉世界后起服，到一个探针客户端收到出生位置为止，包括生成出生区域；"
        "Java 两家还包括 JVM 启动和 10 GB 堆的预触（AlwaysPreTouch）。内存是 macOS 的物理占用"
        "（phys_footprint，算上被系统压缩的页）：JVM 预触过的堆闲着会被压缩，RSS 会很小，"
        "不能拿来比。空载是探针断开后的 60 秒，接着再量第 70–130 秒：Bamboo 照原版缺省 "
        "pause-when-empty-seconds=60 这时已暂停 tick；Paper / Folia 生成的 server.properties 开箱是 "
        "-1，不暂停，第二段仍是空服在跑。",
        "Cold start: from launching on a deleted world until a probe client "
        "receives its spawn position, spawn area generation included; for the "
        "Java servers this also covers JVM start-up and pre-touching the 10 GB "
        "heap (AlwaysPreTouch). Memory is the macOS physical footprint "
        "(phys_footprint, compressed pages included): an idle pre-touched JVM "
        "heap gets compressed and its RSS looks tiny, so RSS is not comparable. "
        "Idle is the 60 s after the probe leaves, then 70–130 s is measured "
        "too: Bamboo follows the vanilla default pause-when-empty-seconds=60 "
        "and has paused ticking by then, while Paper and Folia generate -1 "
        "(never pause) out of the box and keep ticking the empty server.",
    ),
    "explore-20": (
        "20 名假玩家从出生点各朝一个方向以 33 格/秒飞（约等于鞘翅加烟花），视距 10。"
        "和原版客户端一样，脚下区块还没收到就停在原地等。采样窗口是第 15–75 秒。"
        "Paper / Folia 开箱只开 3 条区块工作线程（日志：Paper is using 3 worker threads），"
        "Bamboo 的区块计算池开箱是逻辑核数减 1（这台机器 13 条），区块吞吐的差距里有一大块"
        "来自缺省线程数，看 CPU 一栏。",
        "20 bots fly out from spawn in different directions at 33 blocks/s "
        "(about elytra with rockets), view distance 10. Like the vanilla "
        "client they stand still while the chunk underfoot has not arrived. "
        "Sampled from 15 s to 75 s. Out of the box Paper and Folia run 3 chunk "
        "worker threads (log: Paper is using 3 worker threads) while Bamboo's "
        "chunk pool uses logical cores minus one (13 here), so much of the "
        "throughput gap is default thread counts; see the CPU row.",
    ),
    "spread": (
        "假玩家每 4 人一处，地点之间隔 128 个区块、按螺旋排开并跳过出生点；各自用 /tp 到 "
        "y=200 悬空等中心区块，再落到地面，在 8 格半径里走动。最后 60 秒采样。命令往返是"
        "每名假玩家每 5 秒发一次 /seed 到收到回执，要经过服务端的 tick 线程（Folia 是所在区域"
        "的线程）；网络层往返是 ping/pong，三家都在网络层直接回，不经过 tick。"
        "Folia 开箱的 tick 线程数按它自己的公式在 14 核上是 1（日志：initial 1 target "
        "thread(s)），所有区域轮流用这一个线程。",
        "Bots stand in groups of 4, spots 128 chunks apart on a spiral that "
        "skips spawn; each one /tp's to y=200, hovers until the centre chunk "
        "arrives, drops to the ground and walks within an 8-block radius. The "
        "last 60 s are sampled. Command round trip: every bot sends /seed "
        "every 5 s and waits for the reply, which goes through the tick thread "
        "(Folia: the owning region's thread). Network round trip is ping/pong, "
        "answered in the network layer by all three. Out of the box "
        "Folia's own formula gives 1 tick thread on 14 cores (log: initial 1 "
        "target thread(s)), shared by all regions.",
    ),
    "entities": (
        "一名站在出生点的假玩家（创造模式、已 op）用 execute … positioned over "
        "motion_blocking_no_leaves run summon，每秒 100 条，在周围 48×48 格里召唤牛、羊、猪、鸡"
        "各四分之一；召唤完等 20 秒再采样 60 秒。三家都实现了这四种动物的 AI。窗口末尾用 "
        "execute if entity 数一次每种动物，见原始数据的 mob_counts（普通难度，会有自然刷新的"
        "生物，所以略多于召唤数）。",
        "One bot standing at spawn (creative, op) summons cows, sheep, pigs and "
        "chickens in equal shares on a grid within 48×48 blocks, using execute "
        "... positioned over motion_blocking_no_leaves run summon at 100 "
        "commands/s; 20 s after the last one, 60 s are sampled. All three "
        "implement these animals' AI. At the end of the window each kind is "
        "counted with execute if entity (mob_counts in the raw data; natural "
        "spawning on normal difficulty adds a few).",
    ),
}
for _id in list(SCENARIOS):
    for _prefix in ("spread", "entities"):
        if _id.startswith(_prefix + "-"):
            NOTES[_id] = NOTES[_prefix]

# results.json 顶层的「怎么量的」。
# The "how it was measured" block at the top of results.json.
METHOD = {
    "server_properties": PROPERTIES,
    "rounds": "at least 3 per server and scenario, run one at a time, server order rotated "
              "every round; the median and every round are reported",
    "tps": "client-side: 20 × (periodic set_time packets) / (sum of their arrival intervals), "
           "over all bots in the window; Folia sends them per region. Bamboo's set_time comes "
           "from its master thread and cannot show a lagging detached island, so for Bamboo the "
           "lower of that and the player-weighted island tick rate from its own 10 s profile "
           "reports inside the window is used (slowest bot: the slowest island with players)",
    "cpu": "server process user+system CPU time over wall time from ps, in % of one core",
    "memory": "macOS physical footprint (footprint -p), compressed and swapped pages included; "
              "RSS and the JVM heap in use are in the raw data",
    "bots": "bamboo-loadtest on the same machine (its CPU is in raw bots_window); creative "
            "mode, client view distance 10, no rendering",
    "noise": "whole-machine busy share (iostat us+sy) minus server and bots; a run above the "
             "limit is discarded and repeated (rejected.jsonl), the value is kept per run",
}


def metrics_for(scenario):
    if scenario in METRICS:
        return METRICS[scenario]
    if scenario.startswith("explore"):
        return EXPLORE_METRICS
    if scenario.startswith("spread"):
        return SPREAD_METRICS
    return BOT_METRICS + [SPREAD_METRICS[-1]]


def load_results(results):
    runs = {}
    for path in sorted(Path(results).glob("*/*/round-*/result.json")):
        result = json.loads(path.read_text())
        runs.setdefault(result["scenario"], {}).setdefault(result["server"], []).append(result)
    for scenario in runs.values():
        for server_runs in scenario.values():
            server_runs.sort(key=lambda r: r["round"])
    return runs


def rounded(value):
    return None if value is None else round(float(value), 3)


def sysctl(name):
    return subprocess.run(["sysctl", "-n", name], capture_output=True, text=True).stdout.strip()


def machine_info():
    """机器型号、CPU、核数、内存、系统版本（汇总时现量，和跑的是同一台机器）。"""
    product = subprocess.run(["sw_vers", "-productVersion"], capture_output=True, text=True)
    build = subprocess.run(["sw_vers", "-buildVersion"], capture_output=True, text=True)
    performance = sysctl("hw.perflevel0.physicalcpu")
    efficiency = sysctl("hw.perflevel1.physicalcpu")
    return {
        "model": sysctl("hw.model"),
        "cpu": sysctl("machdep.cpu.brand_string"),
        "cores": int(sysctl("hw.ncpu") or 0),
        "performance_cores": int(performance) if performance else None,
        "efficiency_cores": int(efficiency) if efficiency else None,
        "memory_gib": round(int(sysctl("hw.memsize") or 0) / 2 ** 30),
        "os": f"macOS {product.stdout.strip()} ({build.stdout.strip()})",
    }


def servers_info(java_home):
    # 服务端二进制从本分支和 main 的分叉点构建（本分支只改压测工具和这个脚本）。
    # The server binary is built at this branch's fork point from main (the
    # branch only changes the load tester and this script).
    head = subprocess.run(["git", "-C", str(REPO), "merge-base", "HEAD", "origin/main"],
                          capture_output=True, text=True).stdout.strip()[:9]
    java = ""
    if java_home:
        out = subprocess.run([str(Path(java_home) / "bin" / "java"), "-version"],
                             capture_output=True, text=True)
        java = " / ".join(line.strip() for line in out.stderr.splitlines()[:2])
    jvm = {"java": java, "flags": JVM_FLAGS,
           "source": "https://docs.papermc.io/paper/aikars-flags"}
    return {
        "bamboo": {
            "version": f"main @ {head}",
            "build": "cargo dist-server (target/dist/bamboo), default bamboo.toml",
            "commit": head,
        },
        "paper": {"version": SERVERS["paper"]["version"], "jvm": jvm,
                  "jar_sha256": SERVERS["paper"]["sha256"], "config": "out of the box"},
        "folia": {"version": SERVERS["folia"]["version"], "jvm": jvm,
                  "jar_sha256": SERVERS["folia"]["sha256"], "config": "out of the box"},
    }


def columns(rows):
    """每秒一行的列表改成按列存，原始文件小一半。"""
    if not rows:
        return None
    keys = list(rows[0])
    return {key: [row.get(key) for row in rows] for key in keys}


def slim_machine(snapshot):
    # 只留忙碌度、负载和等了多久；进程名是这台机器的私事，不进仓库。
    # Keep busy share, load and wait; process names stay off the repository.
    if not isinstance(snapshot, dict):
        return snapshot
    return {key: snapshot[key] for key in ("busy_pct", "loadavg", "waited_secs", "load")
            if key in snapshot}


def client_seconds(run_dir, window):
    """每秒收到的区块数（整轮，看区块什么时候发完）和窗口内等区块的客户端刻数（从 client.json 读）。

    Chunks received per second over the whole run (to see when loading
    finished) and client ticks spent waiting for chunks inside the window.
    """
    try:
        report = json.loads((run_dir / "client.json").read_text())
    except (OSError, ValueError):
        return None
    seconds = report.get("seconds", [])
    return {
        "chunks_in_whole_run": [second.get("chunks_in") for second in seconds],
        "window_from": int(window[0]),
        "chunk_waits": [second.get("chunk_waits")
                        for second in seconds[int(window[0]):int(window[1])]],
    }


def rejected_counts(results):
    """每个场景、每家因噪声作废重跑了几次（rejected.jsonl）。"""
    counts = {}
    path = Path(results) / "rejected.jsonl"
    if path.exists():
        for line in path.read_text().splitlines():
            if line.strip():
                record = json.loads(line)
                per = counts.setdefault(record["scenario"], {})
                per[record["server"]] = per.get(record["server"], 0) + 1
    return counts


def scenario_entry(scenario_id, source, by_server, rejected):
    """一个场景在 results.json 里的条目。source 是 SCENARIOS 里的场景名（定指标和说明）。"""
    metrics = []
    for metric_id, zh, en, unit, better, read in metrics_for(source):
        # 没测或测不了的值不写 0：那一轮不进 runs，一个都没有时 runs 是 []、median 是 null
        # （画图的一方会把 0 当成真实的 0）。
        # Missing values are never written as 0: such a round is left out of
        # runs, and with none at all runs is [] and median is null.
        median, values = {}, {}
        for server in SERVERS:
            present = []
            for run in by_server.get(server, []):
                try:
                    value = read(run)
                except (KeyError, TypeError, ZeroDivisionError):
                    value = None
                if value is not None:
                    present.append(rounded(value))
            values[server] = present
            median[server] = rounded(statistics.median(present)) if present else None
        metrics.append({"id": metric_id, "title_zh": zh, "title_en": en, "unit": unit,
                        "better": better, "median": median, "runs": values})
    zh, en = TITLES.get(source, (source, source))
    notes_zh, notes_en = NOTES.get(source, ("", ""))
    # 假玩家自己用的 CPU 不是服务端的指标，单独放，不进 metrics（免得画成三家的比较）。
    # The bots' own CPU is not a server metric, so it stays out of metrics.
    bots = {server: [rounded(run["bots_window"]["cpu_cores"] * 100)
                     for run in by_server.get(server, []) if run.get("bots_window")]
            for server in SERVERS}
    return {
        "id": scenario_id, "title_zh": zh, "title_en": en, "metrics": metrics,
        "notes_zh": notes_zh, "notes_en": notes_en, "raw": f"raw/{scenario_id}/",
        "bots_cpu": {"unit": "% of one core",
                     "median": {s: rounded(statistics.median(v)) if v else None
                                for s, v in bots.items()},
                     "runs": bots},
        "rejected_runs": {server: rejected.get(server, 0) for server in SERVERS},
    }


def write_raw(raw, scenario_id, source, server, run, results):
    slim = {key: run.get(key) for key in (
        "server", "scenario", "round", "machine_before", "machine_after", "startup",
        "idle", "idle_paused", "idle_gc", "idle_paused_gc", "idle_profile",
        "idle_paused_profile", "idle_heap", "startup_window", "heap", "window",
        "bots_window", "client", "client_summary", "self_report", "gc", "mob_counts",
        "noise_pct", "attempt", "stop_secs", "matched_threads")
        if run.get(key) is not None}
    for key in ("machine_before", "machine_after"):
        if key in slim:
            slim[key] = slim_machine(slim[key])
    if "idle_series" in run:
        slim["idle_series"] = columns(run.get("idle_series"))
        slim["idle_paused_series"] = columns(run.get("idle_paused_series"))
    else:
        slim["series"] = columns(run.get("series"))
        window = SCENARIOS[source].get("window")
        if window:
            run_dir = Path(results) / source / server / f"round-{run['round']}"
            slim["client_seconds"] = client_seconds(run_dir, window)
    target = raw / scenario_id
    target.mkdir(exist_ok=True)
    (target / f"{server}-round-{run['round']}.json").write_text(
        json.dumps(slim, ensure_ascii=False, separators=(",", ":")) + "\n"
    )


MATCHED_NOTE = (
    "补充对比，不是主结果：Paper / Folia 的 chunk-system.worker-threads 设成 {workers}"
    "（Bamboo 区块计算池的开箱值），Folia 的 threaded-regions.threads 设成 {ticks}"
    "（Bamboo 岛线程的开箱值），别的照旧。Bamboo 开箱就是这些线程数，没有另跑，它的数字"
    "直接取自主结果的同一场景（raw/{source}/）。",
    "Supplementary, not a main result: Paper and Folia run with "
    "chunk-system.worker-threads {workers} (Bamboo's chunk pool default) and "
    "Folia with threaded-regions.threads {ticks} (Bamboo's island thread "
    "default), nothing else changed. Bamboo already runs these thread counts "
    "out of the box and was not run again; its figures are the main result "
    "for the same scenario (raw/{source}/).",
)


def summarize(args):
    runs = load_results(args.results)
    rejected = rejected_counts(args.results)
    out = Path(args.out)
    raw = out / "raw"
    raw.mkdir(parents=True, exist_ok=True)
    scenarios = []
    for scenario in SCENARIOS:
        if scenario not in runs:
            continue
        scenarios.append(scenario_entry(scenario, scenario, runs[scenario],
                                        rejected.get(scenario, {})))
        for server, server_runs in runs[scenario].items():
            for run in server_runs:
                write_raw(raw, scenario, scenario, server, run, args.results)
    supplementary = []
    if args.matched:
        matched = load_results(args.matched)
        matched_rejected = rejected_counts(args.matched)
        for scenario in SCENARIOS:
            if scenario not in matched:
                continue
            scenario_id = f"{scenario}-matched-threads"
            by_server = {server: server_runs for server, server_runs in matched[scenario].items()
                         if server != "bamboo"}
            by_server["bamboo"] = runs.get(scenario, {}).get("bamboo", [])
            entry = scenario_entry(scenario_id, scenario, by_server,
                                   matched_rejected.get(scenario, {}))
            values = {"workers": max(1, CORES - 1), "ticks": min(8, max(2, CORES // 2)),
                      "source": scenario}
            entry["title_zh"] += "（Paper / Folia 线程数对齐 Bamboo）"
            entry["title_en"] += " (Paper / Folia threads matched to Bamboo)"
            entry["notes_zh"] = MATCHED_NOTE[0].format(**values) + entry["notes_zh"]
            entry["notes_en"] = MATCHED_NOTE[1].format(**values) + " " + entry["notes_en"]
            entry["bamboo_runs_from"] = scenario
            entry["rejected_runs"]["bamboo"] = rejected.get(scenario, {}).get("bamboo", 0)
            entry["matched_threads"] = {
                server: server_runs[0].get("matched_threads")
                for server, server_runs in matched[scenario].items() if server != "bamboo"
            }
            supplementary.append(entry)
            for server, server_runs in matched[scenario].items():
                if server == "bamboo":
                    continue
                for run in server_runs:
                    write_raw(raw, scenario_id, scenario, server, run, args.matched)
    document = {
        "generated": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "machine": machine_info(),
        "servers": servers_info(args.java_home),
        "method": METHOD,
        "scenarios": scenarios,
    }
    if supplementary:
        document["supplementary_scenarios"] = supplementary
    (out / "results.json").write_text(json.dumps(document, ensure_ascii=False, indent=1) + "\n")
    print(f"wrote {out / 'results.json'} and {raw}")


def fmt(value, unit):
    if value is None:
        return "—"
    if unit == "tick/s":
        return f"{value:.2f}"
    if unit in ("MiB", "chunk/s") or abs(value) >= 100:
        return f"{value:.0f}"
    if abs(value) >= 10:
        return f"{value:.1f}"
    return f"{value:.2f}"


UNITS_ZH = {"s": "秒", "MiB": "MiB", "% of one core": "% 单核", "tick/s": "刻/秒",
            "chunk/s": "区块/秒", "ms": "毫秒", "%": "%"}


def tables(args):
    """把 results.json 印成文档用的 Markdown 表：每个场景一张中位数表、一张逐轮表。"""
    document = json.loads(Path(args.results_json).read_text())
    names = {"bamboo": "Bamboo", "paper": "Paper", "folia": "Folia"}
    for scenario in document["scenarios"] + document.get("supplementary_scenarios", []):
        servers = [s for s in ("bamboo", "paper", "folia")
                   if any(m["runs"].get(s) for m in scenario["metrics"])]
        print(f"### {scenario['title_zh']}（`{scenario['id']}`）\n")
        print("| 指标 | " + " | ".join(names[s] for s in servers) + " |")
        print("|---|" + "---:|" * len(servers))
        for metric in scenario["metrics"]:
            better = "越高越好" if metric["better"] == "higher" else "越低越好"
            unit = UNITS_ZH.get(metric["unit"], metric["unit"])
            cells = [fmt(metric["median"].get(s), metric["unit"]) for s in servers]
            print(f"| {metric['title_zh']}（{unit}，{better}） | " + " | ".join(cells) + " |")
        print()
        bots = scenario.get("bots_cpu", {}).get("median", {})
        if any(bots.get(s) is not None for s in servers):
            print("假玩家自己的 CPU（中位数，% 单核）：" + "，".join(
                f"{names[s]} {fmt(bots.get(s), '% of one core')}" for s in servers) + "。", end="")
        rejected = scenario.get("rejected_runs", {})
        print("因噪声作废重跑：" + "，".join(f"{names[s]} {rejected.get(s, 0)} 次" for s in servers)
              + "。\n")
        print("<details><summary>逐轮原始值</summary>\n")
        print("| 指标 | 服务端 | " + " | ".join(
            f"第 {i + 1} 轮" for i in range(max(len(m["runs"].get(s) or [])
                                              for m in scenario["metrics"] for s in servers))
        ) + " |")
        rounds = max(len(m["runs"].get(s) or []) for m in scenario["metrics"] for s in servers)
        print("|---|---|" + "---:|" * rounds)
        for metric in scenario["metrics"]:
            for server in servers:
                values = metric["runs"].get(server) or []
                cells = [fmt(v, metric["unit"]) for v in values] + [""] * (rounds - len(values))
                print(f"| {metric['title_zh']} | {names[server]} | " + " | ".join(cells) + " |")
        print("\n</details>\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    default_root = os.environ.get("BENCH_VS_ROOT", str(REPO / ".deps" / "bench-vs"))
    default_java = os.environ.get("JAVA_HOME", "")

    def common(p):
        p.add_argument("--root", default=default_root, help="Paper/Folia/Bamboo 服务端目录的上级")
        p.add_argument("--java-home", default=default_java)

    p = sub.add_parser("prepare", help="准备目录、核对或下载 jar、只打补丁")
    common(p)
    p.set_defaults(func=prepare)

    for name, func in (("run", None), ("suite", suite)):
        p = sub.add_parser(name)
        common(p)
        p.add_argument("--results", required=True)
        p.add_argument("--bamboo-bin", default=str(REPO / "target" / "dist" / "bamboo"))
        p.add_argument("--keep-world", action="store_true")
        p.add_argument("--matched-threads", action="store_true",
                       help="补充对比：Paper / Folia 的线程数对齐 Bamboo 开箱的值（主结果不用）")
        if name == "run":
            p.add_argument("--server", required=True, choices=sorted(SERVERS))
            p.add_argument("--scenario", required=True, choices=sorted(SCENARIOS))
            p.add_argument("--round", type=int, default=1)
            p.add_argument("--stack-samples", type=int, default=0,
                           help="诊断用：窗口里取多少份 Paper 主线程的栈（会拖慢服务端，别和正式结果混用）")
            p.set_defaults(func=lambda a: run_one(a, a.server, a.scenario, a.round))
        else:
            p.add_argument("--servers", default="bamboo,paper,folia")
            p.add_argument("--scenarios", default=",".join(SCENARIOS))
            p.add_argument("--rounds", type=int, default=3)
            p.add_argument("--first-round", type=int, default=1)
            p.add_argument("--resume", action="store_true")
            p.set_defaults(func=func)

    p = sub.add_parser("summarize", help="把结果目录汇总成 results.json 和 raw/")
    p.add_argument("--results", required=True)
    p.add_argument("--out", default=str(REPO / "docs" / "bench"))
    p.add_argument("--java-home", default=default_java)
    p.add_argument("--matched", help="线程数对齐的补充结果目录（suite --matched-threads 的输出）")
    p.set_defaults(func=summarize)

    p = sub.add_parser("tables", help="把 results.json 印成 Markdown 表")
    p.add_argument("results_json")
    p.set_defaults(func=tables)

    args = parser.parse_args()
    if getattr(args, "java_home", None) == "" and args.command not in ("summarize", "tables"):
        sys.exit("--java-home (或 JAVA_HOME) 要指向 JDK 25")
    args.func(args)


if __name__ == "__main__":
    main()
