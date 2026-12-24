#!/usr/bin/env python3
"""长时间运行测试：假玩家反复进出、分头跑图、空服回收、控制台命令、自动存盘、关服再开。

只用标准库，macOS 和 Linux 都能跑。服务器目录是自己新建的临时目录。
退出码：0 通过，1 有判定项没过，2 环境或参数不对、没跑成。用法和判定口径见同目录 README.md。

Soak test: bots join and leave, explore apart, the empty server reclaims memory, console
commands, autosave, clean restarts. Exit code 0 = passed, 1 = a check failed, 2 = did not run.
"""

import argparse
import json
import os
import platform
import re
import resource
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
MIB = 1024.0 * 1024.0
MACOS = platform.system() == "Darwin"

# 关服超过这么久算挂起；超过 SLOW_STOP 只提醒。 / Stop limits in seconds.
STOP_LIMIT = 90
SLOW_STOP = 20
SAVE_ALL_LIMIT = 60
# 没跑新图的一轮之后，空服内存平均涨多少 MiB 算泄漏（另有谷值的 1%，取大的）。占用含分配器碎片，
# 噪声大，所以放宽。一轮新生成的区块少于 SAME_GROUND 就算没跑新图。
# Growth per old-ground cycle that counts as a leak, or 1% of the valley if larger. The
# footprint includes fragmentation, hence the wider limit.
LIVE_LIMIT = 4
FOOTPRINT_LIMIT = 25
REGION_FILE_CACHE = 256  # 服务端每个维度缓存的区域文件上限 / region files cached per dimension
SAME_GROUND = 2000
# 跑新图时平均每个新区块留下多少 KiB 算没放掉（区块本身是几十 KiB）。
# Memory kept per newly generated chunk that counts as a leak; a chunk takes tens of KiB.
PER_CHUNK_LIMIT = 10
# 已加载、停放的区块少于这么多就算卸完。 / Below these counts the unloading is finished.
LEFT_LOADED = 32
LEFT_PARKED = 200
# 世界生成缓存空闲多久释放；服务端缺省空服多久暂停（暂停后区块不再卸载）。
# Idle release of the generation caches; the default empty pause, after which unloading stops.
CACHE_IDLE = 30
DEFAULT_PAUSE = 60
PAUSING = r"Server empty for \d+ seconds, pausing"
# 在线时已加载的区块超过「视野加 5 秒飞行尾迹」的这么多倍，就是卸载跟不上。
# Loaded chunks above this many times the views plus a 5 s flight trail: unloading falls behind.
LOADED_FACTOR = 3
# 官方 6000 刻自动存盘一次；空服暂停会重置，所以要有一轮在线时间比它长。
# Autosave is every 6000 ticks and resets on the empty pause, so one round plays longer.
AUTOSAVE_SECONDS = 300

# 每条都是「存盘 / 读盘出了问题」的日志，级别是 WARN 也算不过。
# Log lines that mean saving or loading went wrong, whatever their level.
SAVE_TROUBLE = re.compile(
    r"chunk IO (write|flush) failed|save-all failed|could not (save|encode|replace|write|serialize|decode)"
    r"|not saved|may not have been saved|changes after their last save are lost|chunk read failed"
    r"|could not read chunk|chunk decode problem|bad (entity|POI) NBT|level\.dat failed to load"
    r"|unreadable saved|Failed to parse|writes pending at shutdown|automatic world backup failed"
    r"|Low disk space", re.I)
# 已知无害的 WARN：配置提示、假玩家的动作校正。其余 WARN 列出来给人看，不判失败。
# Known harmless warnings; any other warning is listed but does not fail the run.
KNOWN_WARN = re.compile(
    r"keys are not implemented by Bamboo|moved (too quickly|wrongly)!|mismatch in destroy block pos"
    r"|Can't keep up!|an island can't keep up", re.I)
# 这几条命令本来都该成功；只认明确的报错，不认反馈文字的细节。
# These commands should all succeed; only clear error replies count.
BAD_REPLY = re.compile(r"not allowed|is required to run|Unknown or incomplete|Incorrect argument|unexpected error|"
                       r"No (player|entity) was found|<--\[HERE\]", re.I)
LEVEL = re.compile(r"^\S+ \S+\s+(TRACE|DEBUG|INFO|WARN|ERROR)\s+(.*)$")


class SoakError(Exception):
    """测不下去了（服务端退出、等不到日志）。 / The run cannot go on."""


# ---------------------------------------------------------------- 采样 / sampling


def run_text(command, timeout=30):
    try:
        return subprocess.run(command, capture_output=True, text=True, timeout=timeout).stdout
    except (OSError, subprocess.TimeoutExpired):
        return ""


def memory(pid):
    """(占用 MiB, RSS MiB)。macOS 的占用是物理占用（活动监视器「内存」一栏），Linux 用匿名页加换出页。

    macOS 的 RSS 含已经还给系统但还没被收走的页，空服后不降，不能拿来判断泄漏。反过来，那些页
    被重新用上时物理占用不一定加回去，所以放过一次内存以后占用会偏低。峰值两个都记，真实值在
    中间；Linux 没有这个问题。

    Memory and RSS. macOS RSS keeps pages the allocator already returned and never falls, so
    leaks are judged on the physical footprint. That one can read low once such pages are
    reused, so both are kept for the peak and the truth lies between. Linux has neither problem.
    """
    if MACOS:
        out = run_text(["footprint", "-p", str(pid), "--noCategories", "-f", "bytes"], 20)
        now = re.search(r"phys_footprint:\s*(\d+) B", out)
        rss = run_text(["ps", "-o", "rss=", "-p", str(pid)]).strip()
        return int(now[1]) / MIB if now else None, int(rss) / 1024 if rss.isdigit() else None
    try:
        text = Path(f"/proc/{pid}/status").read_text()
    except OSError:
        return None, None
    field = {k: int(v) / 1024 for k, v in re.findall(r"^(\w+):\s+(\d+) kB", text, re.M)}
    return field.get("RssAnon", field.get("VmRSS", 0.0)) + field.get("VmSwap", 0.0), field.get("VmRSS")


def live_heap(pid, save_to):
    """macOS：malloc 里还没释放的字节数，MiB。空服暂停后才调：`heap` 会让进程停约一秒。

    占用 = 活着的数据 + 分配器留着的碎片，碎片每次差几百 MiB；活数据几乎没有噪声，拿它判断
    泄漏才准。按大小分的个数存进文件，两轮一比就知道涨的是哪一档。

    macOS only: bytes still allocated in malloc. Fragmentation swings by hundreds of MiB
    while live bytes barely move, so they are the better leak signal. The per-size counts
    are kept, so two cycles can be compared. `heap` suspends the process for about a second.
    """
    if not MACOS:
        return None
    out = run_text(["heap", "-s", str(pid)], 120)
    match = re.search(r"^All zones: (\d+) nodes \((\d+) bytes\)", out, re.M)
    if not match:
        return None
    save_to.write_text(out)
    return round(int(match[2]) / MIB, 2)


def handles(pid):
    """(线程数, 打开的文件描述符数)。 / Thread and open descriptor counts."""
    if MACOS:
        threads = max(0, len(run_text(["ps", "-M", "-p", str(pid)]).splitlines()) - 1)
        files = sum(1 for line in run_text(["lsof", "-n", "-P", "-p", str(pid), "-F", "f"]).splitlines()
                    if re.match(r"f\d", line))
        return threads or None, files or None
    try:
        return len(os.listdir(f"/proc/{pid}/task")), len(os.listdir(f"/proc/{pid}/fd"))
    except OSError:
        return None, None


class Sampler(threading.Thread):
    """每 3 秒读一次占用，给在线期间的峰值用。 / Memory every 3 s, for the peak while playing."""

    def __init__(self, pid):
        super().__init__(daemon=True)
        self.pid = pid
        self.rows = []
        self.done = threading.Event()

    def run(self):
        while not self.done.wait(3.0):
            now, rss = memory(self.pid)
            if now:
                self.rows.append((time.monotonic(), now, rss or 0))

    def peak(self, start, end, column=1):
        """区间里的最大值：column 1 是占用，2 是 RSS。 / Column 1 is the footprint, 2 the RSS."""
        return max((row[column] for row in self.rows if start <= row[0] <= end), default=None)


# ---------------------------------------------------------------- 服务端 / server


class Server:
    def __init__(self, args, directory, results, session):
        self.session = session
        self.directory = directory
        self.lines = []
        self.frozen = []  # 量内存时进程被 heap 停住的时段 / spans where `heap` suspended it
        self.lock = threading.Lock()
        self.log_path = results / f"server-{session}.log"
        self.log = open(self.log_path, "w")
        # shell 里的 RUST_LOG=warn 会吞掉 INFO；BAMBOO_* 会盖过配置，都不带进去。
        # An inherited RUST_LOG hides INFO lines and BAMBOO_* overrides the configuration.
        env = {k: v for k, v in os.environ.items() if k != "RUST_LOG" and not k.startswith("BAMBOO_")}
        env["BAMBOO_PROFILE"] = "5"
        limit = None
        if args.open_files:
            hard = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
            limit = lambda: resource.setrlimit(resource.RLIMIT_NOFILE, (args.open_files, hard))  # noqa: E731
        self.started = time.monotonic()
        self.process = subprocess.Popen(
            [str(args.bamboo_bin), "--server-dir", str(directory), f"127.0.0.1:{args.port}"],
            cwd=directory, env=env, text=True, errors="replace", bufsize=1,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, preexec_fn=limit)
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()
        self.sampler = Sampler(self.process.pid)
        self.wait(r"Bamboo is listening on", 0, 60)
        end = time.monotonic() + 60
        while True:
            try:
                socket.create_connection(("127.0.0.1", args.port), 1).close()
                break
            except OSError:
                if time.monotonic() > end:
                    raise SoakError("端口 60 秒内没开") from None
                time.sleep(0.1)
        self.start_seconds = time.monotonic() - self.started
        self.sampler.start()

    @property
    def pid(self):
        return self.process.pid

    def _read(self):
        for line in self.process.stdout:
            now = time.monotonic()
            with self.lock:
                self.lines.append((now, line.rstrip("\n")))
            self.log.write(f"{now - self.started:9.3f} {line}")
            self.log.flush()

    def mark(self):
        with self.lock:
            return len(self.lines)

    def since(self, mark):
        with self.lock:
            return self.lines[mark:]

    def is_frozen(self, at):
        return any(start <= at <= end + 1.5 for start, end in self.frozen)

    def command(self, *commands):
        try:
            for command in commands:
                self.process.stdin.write(command + "\n")
            self.process.stdin.flush()
        except OSError:
            pass

    def find(self, pattern, mark):
        for at, line in self.since(mark):
            match = re.search(pattern, line)
            if match:
                return at, match
        return None

    def wait(self, pattern, mark, timeout, required=True):
        """等 mark 之后出现匹配的一行；服务端退出就报错。 / Wait for a matching line."""
        end = time.monotonic() + timeout
        while True:
            found = self.find(pattern, mark)
            if found:
                return found
            if self.process.poll() is not None:
                raise SoakError(f"服务端自己退出了，退出码 {self.process.returncode}")
            if time.monotonic() > end:
                if required:
                    raise SoakError(f"{timeout} 秒内没等到日志：{pattern}")
                return None
            time.sleep(0.1)

    def ask(self, command, pattern, timeout, every=1.0):
        """反复发命令直到反馈匹配（强加载的区块要过一会儿才到）。 / Repeat until the reply matches."""
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            mark = self.mark()
            self.command(command)
            found = self.wait(pattern, mark, every, required=False)
            if found:
                return found[1]
        return None

    def stop(self, results):
        """正常 stop。挂起时先留一份线程栈再杀。 / Clean stop; keep a stack dump when it hangs."""
        began = time.monotonic()
        self.command("stop")
        hung = False
        try:
            self.process.wait(STOP_LIMIT)
        except subprocess.TimeoutExpired:
            hung = True
            if MACOS:
                run_text(["sample", str(self.pid), "3", "-file",
                          str(results / f"hang-{self.session}.txt")], 60)
            self.kill()
        seconds = time.monotonic() - began
        self.sampler.done.set()
        self.reader.join(5)
        self.log.close()
        return {"seconds": round(seconds, 2), "exit_code": self.process.returncode, "hung": hung}

    def kill(self):
        self.sampler.done.set()
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait()


# ---------------------------------------------------------------- 假玩家 / bots


class Bots:
    def __init__(self, args, results, label, prefix, count, pattern, layout, seconds, window=True):
        self.path = results / f"{label}.json"
        self.count = count
        self.seconds = seconds
        self.ramp = min(count * 0.5, 8.0)
        command = [
            str(args.loadtest_bin), "--addr", f"127.0.0.1:{args.port}", "--bots", str(count),
            "--pattern", pattern, "--layout", layout, "--wait-for-chunks",
            "--client-view-distance", str(args.view_distance), "--duration", str(seconds),
            "--ramp", f"{self.ramp:g}", "--name-prefix", prefix, "--json", str(self.path)]
        if window:
            command += ["--window", f"{self.ramp + 3:g},{seconds - 5:g}"]
        env = {k: v for k, v in os.environ.items() if k != "RUST_LOG"}
        self.began = time.monotonic()
        with open(results / f"{label}.txt", "w") as out:
            self.process = subprocess.Popen(command, stdout=out, stderr=subprocess.STDOUT, env=env)

    def sleep_until(self, second, server):
        """睡到开跑后第 second 秒；服务端中途退出就报错。 / Sleep to that second of the run."""
        while time.monotonic() < self.began + second:
            if server.process.poll() is not None:
                raise SoakError(f"服务端自己退出了，退出码 {server.process.returncode}")
            time.sleep(0.2)

    def finish(self):
        try:
            self.process.wait(self.seconds + 60 - (time.monotonic() - self.began))
        except subprocess.TimeoutExpired:
            self.kill()
        try:
            return json.loads(self.path.read_text())
        except (OSError, ValueError):
            return None

    def kill(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait()


# ---------------------------------------------------------------- 存档 / world files


def region_files(directory):
    return sorted(p for p in (directory / "world").rglob("*.mca") if p.parent.name == "region")


def count_chunks(directory):
    """盘上已生成的区块数：读每个 region 文件头的位置表。 / Chunks on disk, from region headers."""
    total = 0
    for path in region_files(directory):
        with open(path, "rb") as file:
            head = file.read(4096)
        total += sum(1 for i in range(0, len(head) - 3, 4) if head[i:i + 4] != b"\0\0\0\0")
    return total


def check_regions(directory, limit):
    """不靠服务端自己的代码再核对一遍：扇区不越界不重叠，抽样解压并看 NBT 里的坐标。

    An independent check: sectors in range and disjoint; sampled chunks inflate and their
    NBT carries the coordinates of their slot.
    """
    total = count_chunks(directory)
    step = max(1, total // limit)
    seen = sampled = 0
    problems = []
    for path in region_files(directory):
        rx, rz = (int(v) for v in path.name.split(".")[1:3])
        data = path.read_bytes()
        used = {}
        for slot in range(1024 if len(data) >= 8192 else 0):
            entry = int.from_bytes(data[slot * 4:slot * 4 + 4], "big")
            if not entry:
                continue
            seen += 1
            first, sectors = entry >> 8, entry & 0xFF
            where = f"{path.parent.parent.name}/{path.name} 第 {slot} 格"
            if first < 2 or first * 4096 + 5 > len(data):
                problems.append(f"{where}：扇区越界")
                continue
            for sector in range(first, first + sectors):
                if used.setdefault(sector, slot) != slot:
                    problems.append(f"{where}：和第 {used[sector]} 格的扇区重叠")
                    break
            if seen % step:
                continue
            sampled += 1
            at = first * 4096
            length, kind = int.from_bytes(data[at:at + 4], "big"), data[at + 4]
            if kind & 0x80:  # 太大的区块在旁边单独的 .mcc 文件里 / oversized, stored next to it
                continue
            body = data[at + 5:at + 4 + length]
            try:
                nbt = zlib.decompress(body) if kind == 2 else body if kind == 3 else None
            except zlib.error as error:
                problems.append(f"{where}：解压失败 {error}")
                continue
            if nbt is None:
                continue
            want = {b"xPos": rx * 32 + slot % 32, b"zPos": rz * 32 + slot // 32}
            for key, value in want.items():
                tag = b"\x03\x00\x04" + key + value.to_bytes(4, "big", signed=True)
                if tag not in nbt:
                    problems.append(f"{where}：{key.decode()} 不是 {value}")
    return {"chunks": total, "sampled": sampled, "problems": problems[:20], "problem_count": len(problems)}


# ---------------------------------------------------------------- 主流程 / the run


PROPERTIES = {"online-mode": "false", "allow-flight": "true", "gamemode": "creative",
              "level-seed": "20261222", "spawn-protection": "0"}
MARK = "8 200 8"


class Soak:
    def __init__(self, args, directory, results):
        self.args = args
        self.directory = directory
        self.results = results
        self.cycles = []
        self.sessions = []
        self.failures = []   # [(判定项, 说明)]
        self.notes = []
        self.server = None
        self.bots = []
        self.marker = None
        self.far_at = None
        self.left = 0  # 最近一次所有人离开时的日志位置 / log position when everyone last left
        self.bad_commands = set()
        self.began = time.monotonic()

    def log(self, text):
        print(f"[{time.monotonic() - self.began:7.1f}s] {text}", flush=True)

    def fail(self, check, text):
        self.failures.append((check, text))
        self.log(f"不过：{check}：{text}")

    def remaining(self):
        return self.args.minutes * 60 - (time.monotonic() - self.began)

    # ---- 开服和关服 / start and stop

    def start(self):
        number = len(self.sessions) + 1
        self.server = Server(self.args, self.directory, self.results, number)
        self.sessions.append({"session": number, "start_seconds": round(self.server.start_seconds, 2),
                              "start_memory_mib": round(memory(self.server.pid)[0] or 0, 1)})
        self.log(f"第 {number} 次开服，{self.server.start_seconds:.1f} 秒可连接")

    def stop(self, playing):
        """关服。playing：先让人进来跑一会儿，在线时关（区块在途、玩家没存过）。"""
        server, session = self.server, self.sessions[-1]
        if playing:
            bots = self.spawn(f"s{server.session}-stop", "Far", self.args.players, "fly", "spread", 60, False)
            bots.sleep_until(bots.ramp + 12, server)
            self.far_at = self.position("Far0000") or self.far_at
        else:
            # 等到空服暂停再关，顺带走一遍「暂停时存盘」和「暂停中关服」。
            # Stop only after the empty pause, which also covers its save and a paused stop.
            server.wait(PAUSING, self.left, self.args.empty_seconds + 40, required=False)
        chunks = "在线" if playing else "空服暂停后"
        outcome = server.stop(self.results)
        for bots in self.bots:
            bots.kill()
        self.bots.clear()
        self.server = None
        session.update(stop=outcome, stop_while=chunks)
        self.log(f"{chunks}关服 {outcome['seconds']:.1f} 秒，退出码 {outcome['exit_code']}")
        if outcome["hung"]:
            self.fail("关服", f"第 {server.session} 次关服 {STOP_LIMIT} 秒没退出，已杀掉；线程栈在 hang-{server.session}.txt")
        elif outcome["exit_code"] != 0:
            self.fail("关服", f"第 {server.session} 次关服退出码 {outcome['exit_code']}")
        elif outcome["seconds"] > SLOW_STOP:
            self.notes.append(f"第 {server.session} 次关服用了 {outcome['seconds']:.0f} 秒")
        self.scan_log(server)

    def spawn(self, *rest):
        bots = Bots(self.args, self.results, *rest)
        self.bots.append(bots)
        return bots

    # ---- 一轮 / one cycle

    def play(self, number, kind, seconds):
        """在线的一段。new：接着上次的位置往外飞；old：同一批人每次从出生点飞同一条路。

        The online part. `new` bots carry on outwards from where they left; `old` bots fly
        the same routes from spawn every time, so nothing new is generated.
        """
        server, args = self.server, self.args
        churn = 2 if args.players >= 4 else 0
        prefix = "Far" if kind == "new" else "Home"
        mark, started = server.mark(), time.monotonic()
        main = self.spawn(f"c{number:02d}-main", prefix, args.players - churn, "fly", "spread", seconds)
        main.sleep_until(main.ramp + 1, server)
        self.check_marker(number)
        if kind == "new":
            self.check_far_player()
        self.console(
            # 抬到山头以上：假玩家不会绕路，撞上山会一直卡在原地。
            # Lift the bots over the hills; they cannot steer and would stay stuck.
            "execute as @a at @s run tp ~ 170 ~", "list", "time set day", "weather rain",
            f"say soak {number}", "effect give @a minecraft:speed 30 1", "give @a minecraft:oak_log 3",
            f"execute at {prefix}0000 run summon minecraft:zombie ~ ~ ~",
            f"execute at {prefix}0000 run summon minecraft:item ~ ~ ~ "
            "{Item:{id:\"minecraft:stone\",count:1}}")
        # 途中有人反复进出：两个人在出生点走路，每次待 8 秒。
        # Meanwhile two bots keep joining and leaving, walking around spawn.
        extra = {"runs": 0, "connected": 0, "wanted": 0, "drops": []}
        saved = False
        save_mark = level_mtime = None
        level = self.directory / "world" / "level.dat"
        autosave = seconds > AUTOSAVE_SECONDS + 20
        if autosave:
            level_mtime = level.stat().st_mtime
        while churn and time.monotonic() - main.began < seconds - 22:
            bots = self.spawn(f"c{number:02d}-churn{extra['runs']}", "Churn", churn, "walk", "cluster", 8, False)
            bots.sleep_until(9.5, server)
            report = bots.finish()
            self.bots.remove(bots)
            extra["runs"] += 1
            extra["wanted"] += churn
            extra["connected"] += (report or {}).get("connected", 0)
            extra["drops"] += (report or {}).get("drops", [])
            # 长的那轮不发 save-all，好看出 level.dat 是不是自动存的。
            # No save-all in the long cycle, so that level.dat only changes by autosave.
            if not saved and not autosave and time.monotonic() - main.began > seconds / 2:
                saved, save_mark = True, (server.mark(), time.monotonic())
                server.command("save-all")
        if not saved and not autosave:
            main.sleep_until(seconds / 2, server)
            save_mark = (server.mark(), time.monotonic())
            server.command("save-all")
        main.sleep_until(seconds - 4, server)
        autosaved = level.stat().st_mtime > level_mtime if autosave else None
        server.command("weather clear", "kill @e[type=minecraft:item]")
        if kind == "new":
            self.far_at = self.position("Far0000")
        else:
            # 前一条是服主常用的写法，后一条保证人真的回到出生点。
            # The first is what owners type; the second makes sure the bots really go back.
            self.console("tp @a 0 170 0", "execute as @a run tp 0 170 0")
        files = handles(server.pid)[1]
        report = main.finish()
        self.bots.remove(main)
        ended = time.monotonic()
        save_seconds = None
        if save_mark:
            done = server.wait(r"System chat: Saved the game", save_mark[0], SAVE_ALL_LIMIT, required=False)
            if done:
                save_seconds = round(done[0] - save_mark[1], 2)
            else:
                self.fail("存盘", f"第 {number} 轮 save-all {SAVE_ALL_LIMIT} 秒没完成")
        if autosaved is False:
            self.fail("存盘", f"第 {number} 轮在线 {seconds} 秒，level.dat 没有自动存过")
        self.check_clients(number, main.count, report, extra)
        window = (report or {}).get("window") or {}
        lines = [text for _, text in server.since(mark)]
        profile = profile_reports(lines)
        result = {
            "play_seconds": seconds, "players": args.players, "autosaved": autosaved,
            "save_all_seconds": save_seconds, "open_files_playing": files, "churn_joins": extra["connected"],
            "peak_mib": round_or_none(server.sampler.peak(started, ended + 3)),
            "peak_rss_mib": round_or_none(server.sampler.peak(started, ended + 3, 2)),
            "tps": round_or_none(window.get("tps_packets"), 2),
            "tps_worst_bot": round_or_none(window.get("bot_tps_min"), 2),
            "chunks_per_second": round_or_none(window.get("chunks_per_sec")),
            "loaded_peak": profile["loaded_peak"],
            "mspt_mean": round_or_none(profile.get("mspt_mean"), 2),
            "mspt_max": round_or_none(profile.get("mspt_max")),
            "ticks_over_50ms": profile.get("ticks_over_50ms"),
            "load_1min": round(os.getloadavg()[0], 1),
        }
        return result

    def valley(self, mark):
        """空服谷值：等区块卸完、世界生成缓存也过了空闲释放的 30 秒再量，并记下卸完用了多久。

        The empty-server valley: wait until the chunks are gone and the generation caches
        passed their 30 s idle release. Also records how long the unloading took.
        """
        server, left = self.server, time.monotonic()
        drained = None
        while True:
            profile = profile_reports([text for _, text in server.since(mark)])
            waited = time.monotonic() - left
            loaded, parked = profile["loaded_chunks"], profile["parked_chunks"]
            if drained is None and loaded is not None and loaded <= LEFT_LOADED and parked <= LEFT_PARKED:
                drained = round(waited, 1)
            # 暂停以后不再卸载，等也没用。 / Nothing unloads any more once the server pauses.
            if server.find(PAUSING, mark) or (drained is not None and waited > CACHE_IDLE + 8):
                break
            if server.process.poll() is not None:
                raise SoakError(f"服务端自己退出了，退出码 {server.process.returncode}")
            if waited > self.args.empty_seconds + 40:
                self.fail("空服回收", f"空服 {waited:.0f} 秒，既没卸完也没暂停")
                break
            time.sleep(0.5)
        time.sleep(4)
        samples = []
        for _ in range(3):
            now, _ = memory(server.pid)
            if now:
                samples.append(now)
            time.sleep(0.5)
        if not samples:
            raise SoakError("读不到服务端的内存占用")
        threads, files = handles(server.pid)
        began = time.monotonic()
        live = live_heap(server.pid, self.results / f"heap-c{len(self.cycles):02d}.txt")
        server.frozen.append((began, time.monotonic()))
        return {
            "valley_mib": round(statistics.median(samples), 1), "live_mib": live, "drain_seconds": drained,
            "loaded_left": loaded, "parked_left": parked,  # 没有剖析报告就是 None / None without a report
            "threads": threads, "open_files": files, "world_chunks": count_chunks(self.directory),
        }

    def cycle(self, kind, seconds):
        number = len(self.cycles) + 1
        row = {"cycle": number, "session": self.server.session, "kind": kind}
        self.cycles.append(row)
        row.update(self.play(number, kind, seconds))
        self.left = self.server.mark()
        row.update(self.valley(self.left))
        before = self.cycles[-2]["world_chunks"] if number > 1 else 0
        row["new_chunks"] = row["world_chunks"] - before
        live = f"（活数据 {row['live_mib']:.1f}）" if row["live_mib"] else ""
        self.log(f"第 {number} 轮 {KINDS[kind]} {seconds}s：空服 {row['valley_mib']:.0f} MiB{live}，"
                 f"峰值 {row['peak_mib'] or 0:.0f} MiB，TPS {row['tps']}，新区块 {row['new_chunks']}")

    # ---- 检查 / checks

    def console(self, *commands):
        """逐条发控制台命令，回话是报错就记下（同一条只记一次）。 / Send commands, check the replies."""
        for command in commands:
            mark = self.server.mark()
            self.server.command(command)
            found = self.server.wait(r"(?:feedback: System chat: |::chat: \[)(.*)", mark, 3, required=False)
            reply = found[1][1] if found else "3 秒没有回话"
            name = re.sub(r"\d+", "N", command)
            if (not found or BAD_REPLY.search(reply)) and name not in self.bad_commands:
                self.bad_commands.add(name)
                self.fail("控制台命令", f"`{command}`：{reply[:120]}")

    def check_marker(self, number):
        """出生点一格箱子和一个盔甲架：每轮（含重启后）读回上一轮写的，再换新的。

        A chest and an armor stand at spawn: read back what the previous cycle wrote
        (across unloads and restarts), then write the next value.
        """
        server = self.server
        server.command("forceload add 8 8")
        # 离玩家远的强加载区块排在最后；机器太忙时可能一直轮不到，那不是存档问题，分开报。
        # A forced chunk far from every player loads last. On a starved machine it may never get
        # its turn, which is not a storage error, so it is reported on its own.
        if not server.ask(f"execute if loaded {MARK}", r"System chat: Test passed", 60):
            self.fail("区块加载", f"第 {number} 轮：强加载的出生点区块 60 秒还没加载")
            server.command("forceload remove 8 8")
            return
        if self.marker is None:
            placed = server.ask(self.chest(number), r"System chat: Changed the block", 30)
            server.command(f'summon minecraft:armor_stand {MARK} '
                           '{Tags:["soak_marker"],NoGravity:1b,Invulnerable:1b}')
            if not placed:
                raise SoakError("出生点放不下标记箱子")
        else:
            block = f'minecraft:chest{{Items:[{{Slot:0b,id:"minecraft:diamond",count:{self.marker}}}]}}'
            if not server.ask(f"execute if block {MARK} {block}", r"System chat: Test passed", 30):
                self.fail("存档内容", f"第 {number} 轮：上一轮写进箱子的 {self.marker} 个钻石读不回来")
            found = server.ask("execute if entity @e[tag=soak_marker]",
                               r"System chat: Test passed\D*(\d+)", 15)
            if not found or found[1] != "1":
                self.fail("存档内容", f"第 {number} 轮：标记盔甲架应为 1 个，实际 {found[1] if found else 0} 个")
            if not server.ask("setblock " + MARK + " minecraft:air", r"System chat: Changed the block", 10) \
                    or not server.ask(self.chest(number), r"System chat: Changed the block", 10):
                self.fail("存档内容", f"第 {number} 轮：标记箱子换不了")
        self.marker = (number - 1) % 64 + 1
        server.command("forceload remove 8 8")

    @staticmethod
    def chest(number):
        count = (number - 1) % 64 + 1
        return f'setblock {MARK} minecraft:chest{{Items:[{{Slot:0b,id:"minecraft:diamond",count:{count}}}]}}'

    def position(self, name):
        match = self.server.ask(f"data get entity {name} Pos",
                                name + r" has the following entity data: \[(-?[\d.]+)d, (-?[\d.]+)d, (-?[\d.]+)d\]", 5)
        return tuple(float(v) for v in match.groups()) if match else None

    def check_far_player(self):
        """跑图的人重进后应在上次离开的地方附近（玩家存档）。 / Player data keeps the position."""
        if not self.far_at:
            return
        now = self.position("Far0000")
        # 他一直往外飞，重进后只会更远；退回去就是位置没存上。
        # The bot only ever flies outwards, so being closer to spawn means a lost save.
        if now and self.far_at and distance(now) < distance(self.far_at) - 100:
            self.fail("存档内容", f"Far0000 离开前在 {self.far_at}，重进后退回到 {now}")

    def check_clients(self, number, wanted, report, extra):
        if not report:
            self.fail("玩家连接", f"第 {number} 轮假玩家没有写出报告")
            return
        drops = report.get("drops", []) + extra["drops"]
        if report.get("connected", 0) < wanted or extra["connected"] < extra["wanted"]:
            self.fail("玩家连接", f"第 {number} 轮有人进不来：{report.get('login_failures')}，"
                              f"进出的人 {extra['connected']}/{extra['wanted']}")
        if drops:
            self.fail("玩家连接", f"第 {number} 轮 {len(drops)} 人中途掉线：{drops[0].get('reason')}")

    def scan_log(self, server):
        """整份服务端日志：错误、崩溃、存盘问题、落后。 / Scan one whole server log."""
        session = self.sessions[server.session - 1]
        lags, other = [], {}
        for at, line in server.since(0):
            match = LEVEL.match(line)
            level, text = match.groups() if match else (None, line)
            # heap 停住进程造成的落后和警告是测量自己弄出来的。 / Caused by our own measuring.
            if level == "WARN" and server.is_frozen(at):
                continue
            behind = re.search(r"Can't keep up! Running (\d+)ms", text)
            if behind:
                lags.append(int(behind[1]))
            elif "an island can't keep up" in text:
                lags.append(2000)
            if level == "ERROR" or re.search(r"panicked at|the world thread panicked", text):
                self.fail("日志错误", f"第 {server.session} 次开服：{text[:300]}")
            elif level == "WARN" and SAVE_TROUBLE.search(text):
                self.fail("存盘", f"第 {server.session} 次开服：{text[:300]}")
            elif level == "WARN" and not KNOWN_WARN.search(text):
                key = re.sub(r"\d+", "N", text)[:160]
                other[key] = other.get(key, 0) + 1
        session["lag_lines"] = len(lags)
        session["lag_ms_total"] = sum(lags)
        session["lag_ms_max"] = max(lags, default=0)
        session["other_warnings"] = other

    # ---- 收尾 / wrap-up

    def backup(self):
        """离线备份、服务端自己的校验、独立抽查 region。 / Backup, verify, independent region check."""
        binary, directory = str(self.args.bamboo_bin), str(self.directory)
        env = {k: v for k, v in os.environ.items() if k != "RUST_LOG" and not k.startswith("BAMBOO_")}
        out = {}
        for step in ("backup", "verify"):
            extra = ["--backup"] if step == "backup" else ["--verify-backup", out["name"]]
            began = time.monotonic()
            try:
                done = subprocess.run([binary, "--server-dir", directory, *extra], env=env,
                                      capture_output=True, text=True, timeout=1800)
            except subprocess.TimeoutExpired:
                self.fail("备份", f"{step} 30 分钟没跑完")
                return out
            out[f"{step}_seconds"] = round(time.monotonic() - began, 1)
            out[f"{step}_exit"] = done.returncode
            if done.returncode != 0:
                self.fail("备份", f"{step} 退出码 {done.returncode}：{(done.stderr or done.stdout)[-300:]}")
                return out
            if step == "backup":
                archives = sorted((self.directory / "backups").glob("*.zip"), key=lambda p: p.stat().st_mtime)
                if not archives:
                    self.fail("备份", "退出码 0 但 backups/ 里没有 zip")
                    return out
                out["name"] = archives[-1].name
                out["size_mib"] = round(archives[-1].stat().st_size / MIB, 1)
        self.log(f"备份 {out['size_mib']:.0f} MiB，{out['backup_seconds']} 秒；校验 {out['verify_seconds']} 秒")
        return out

    def run(self):
        args = self.args
        play = args.play_seconds
        one = play + 70  # 卸完区块通常要三四十秒到一分钟 / unloading usually takes 30–60 s
        long_play = AUTOSAVE_SECONDS + 45
        # 够长才安排一轮超过 5 分钟的，用来等自动存盘。 / One >5 min cycle when time allows.
        want_long = args.minutes * 60 >= 4 * one + long_play
        order = ["new", "old", "old"]
        in_session = restarts = 0
        self.start()
        while not self.cycles or self.remaining() > one * 0.7:
            if in_session >= args.restart_every:
                restarts += 1
                self.stop(playing=restarts % 2 == 1)
                self.start()
                in_session = 0
            # 每次开服都从「跑新图」开始：世界生成的表和线程缓冲第一次用才分配，算进热身轮。
            # Each session starts on new ground, so lazily built generation data is warm-up.
            kind = order[in_session % len(order)]
            seconds = play
            # 放在第二次开服的最后一个「老地方」轮，前面的谷值序列不受影响。
            if want_long and self.server.session == 2 and in_session >= args.restart_every - 1:
                kind, seconds, want_long = "old", long_play, False
            self.cycle(kind, seconds)
            in_session += 1
        self.stop(playing=restarts % 2 == 0)
        world = check_regions(self.directory, 4000)
        if world["problem_count"]:
            self.fail("存档文件", f"{world['problem_count']} 处：{world['problems'][0]}")
        self.log(f"region 抽查 {world['sampled']} / {world['chunks']} 个区块，{world['problem_count']} 处问题")
        return {"world": world, "backup": self.backup()}

    def abort(self):
        """中途出错或被打断：只停自己起的进程。 / Stop only the processes this script started."""
        for bots in self.bots:
            bots.kill()
        if self.server:
            self.server.kill()


KINDS = {"new": "跑新图", "old": "老地方"}


def round_or_none(value, digits=1):
    return None if value is None else round(value, digits)


def profile_reports(lines):
    """从 BAMBOO_PROFILE 报告里取每刻耗时和已加载区块。区块数取最后一份报告。"""
    totals, over, loaded, parked, most = [], 0, None, None, 0
    for line in lines:
        fields = line.split()
        if not fields:
            continue
        if fields[0] == "tick_total":
            values = {k: float(v) for k, v in re.findall(r"(\w+)=\s*([\d.]+)", line)}
            totals.append((values["samples"], values["mean"], values["max"]))
        elif fields[0] == "ticks_over_50ms":
            over += int(re.search(r"total=(\d+)", line)[1])
        elif fields[0] in ("loaded_chunks", "parked_chunks"):
            value = int(float(re.search(r"max=\s*([\d.]+)", line)[1]))
            if fields[0] == "loaded_chunks":
                loaded, most = value, max(most, value)
            else:
                parked = value
    count = sum(t[0] for t in totals)
    return {"mspt_mean": sum(t[0] * t[1] for t in totals) / count if count else None,
            "mspt_max": max((t[2] for t in totals), default=None),
            "ticks_over_50ms": over, "loaded_chunks": loaded, "loaded_peak": most, "parked_chunks": parked}


def distance(position):
    return (position[0] ** 2 + position[2] ** 2) ** 0.5


# ---------------------------------------------------------------- 判定 / verdict


def valley_steps(cycles, key):
    """同一次开服里相邻两轮谷值之差：[(差, 这一轮的新区块数, 上一轮的新区块数)]，去掉第一轮（热身）。

    还剩一大片区块没卸掉的轮不算：那是「空服回收」的事，混进来就看不出别的在不在涨。

    Valley-to-valley steps within a session with the new chunks of both cycles. The first cycle
    is warm-up: tables are built lazily and the allocator fills up. Cycles that never finished
    unloading are left out; the unloading check reports those.
    """
    cycles = [c for c in cycles if (c["loaded_left"] or 0) <= LEFT_PARKED]
    return [(b[key] - a[key], b["new_chunks"], a["new_chunks"]) for a, b in zip(cycles, cycles[1:])
            if b["session"] == a["session"] and a.get(key) is not None and b.get(key) is not None]


def judge_memory(cycles):
    """返回 (通过, 说明, 数字)。老地方不该涨；新图可以涨一点，但不能涨出整个区块的量。

    Old ground must not grow at all. New ground may (indexes, structure templates), but not
    by anything like the size of the chunks themselves.
    """
    done = [c for c in cycles if c.get("valley_mib") is not None]
    texts, numbers, passed = [], {}, True
    for key, name, limit in (("live_mib", "活数据", LIVE_LIMIT), ("valley_mib", "占用", FOOTPRINT_LIMIT)):
        steps = valley_steps(done, key)
        # 按实际生成了多少新区块分，不按这轮的名字：老地方头一回飞也会补出一些。
        # Split by chunks really generated; the first "old ground" flight still adds some.
        # 跑完新图头一回飞老地方算热身：那时才第一次从磁盘读回这些区块，各种缓存要填。真漏的话，
        # 接着再飞一轮老地方照样涨。
        # The first old-ground flight after new ground is warm-up: it is the first to read those
        # chunks back from disk and fills caches. A real leak keeps growing on the next one too.
        old = [d for d, new, before in steps if new < SAME_GROUND and before < SAME_GROUND]
        warm = [d for d, new, before in steps if new < SAME_GROUND <= before]
        new = [(d, n) for d, n, _ in steps if n >= SAME_GROUND]
        if len(old) < 3:
            if steps:
                texts.append(f"{name}：连着飞老地方的轮数太少，看不出走势")
        else:
            limit = max(limit, statistics.median(c[key] for c in done if c.get(key)) * 0.01)
            mean, rising = statistics.mean(old), sum(d > 0 for d in old) / len(old)
            bad = mean > limit and rising >= 0.7
            passed &= not bad
            numbers[f"{key}_old_ground"] = {"steps_mib": [round(d, 1) for d in old],
                                            "mean_mib": round(mean, 1), "limit_mib": round(limit, 1)}
            texts.append(f"{name}：连着飞老地方的 {len(old)} 轮平均每轮 {mean:+.1f} MiB，{rising:.0%} 的轮在涨"
                         f"（门槛 {limit:.0f} MiB 且 70%）{'，持续上涨' if bad else ''}")
        if warm:
            numbers[f"{key}_warm_up"] = {"steps_mib": [round(d, 1) for d in warm]}
            texts.append(f"{name}：跑完新图头一回飞老地方的 {len(warm)} 轮平均 {statistics.mean(warm):+.1f} MiB（热身，不判）")
        if new:
            chunks = sum(n for _, n in new)
            each = sum(d for d, _ in new) * 1024 / chunks
            numbers[f"{key}_new_ground"] = {"steps_mib": [round(d, 1) for d, _ in new], "new_chunks": chunks,
                                            "kib_per_chunk": round(each, 2)}
            texts.append(f"{name}：跑新图的 {len(new)} 轮平均每个新区块 {each:+.1f} KiB")
            # 占用在新图轮里起落太大，只拿活数据判。 / The footprint is too noisy to judge here.
            if key == "live_mib" and len(new) >= 3 and each > PER_CHUNK_LIMIT:
                passed = False
                texts[-1] += f"，超过 {PER_CHUNK_LIMIT} KiB，像是卸载后没放掉"
    texts = texts or ["轮数太少，看不出走势"]
    left_out = sum((c["loaded_left"] or 0) > LEFT_PARKED for c in done)
    if left_out:
        texts.append(f"另有 {left_out} 轮离开后还剩大片区块没卸，没算进来")
    return passed, "；".join(texts), numbers


def judge(soak, extra):
    """所有判定项，各一行。 / Every check, one line each."""
    cycles = [c for c in soak.cycles if "valley_mib" in c]
    failed = {}
    for check, text in soak.failures:
        failed.setdefault(check, []).append(text)
    checks = []

    def add(name, detail, passed=True):
        problems = failed.pop(name, [])
        checks.append({"name": name, "passed": passed and not problems,
                       "detail": "；".join(problems[:5]) + (f"（共 {len(problems)} 条）" if len(problems) > 5 else "")
                       if problems else detail})

    add("运行", f"{len(cycles)} 轮，开服 {len(soak.sessions)} 次")
    passed, text, numbers = judge_memory(cycles)
    add("空服内存走势", text, passed)
    stuck = [c for c in cycles if c["drain_seconds"] is None]
    drains = [c["drain_seconds"] for c in cycles if c["drain_seconds"] is not None]
    slow = [s for s in drains if s > DEFAULT_PAUSE]
    text = f"离开后 {min(drains):.0f}–{max(drains):.0f} 秒卸完区块" if drains else "没有一轮卸得完"
    if slow:
        text += f"，其中 {len(slow)} 轮超过 {DEFAULT_PAUSE} 秒：按缺省的空服暂停，剩下的会一直占着内存"
    if stuck:
        text += "；" + "、".join(f"第 {c['cycle']} 轮暂停时还剩 {c['loaded_left']} 个加载、{c['parked_left']} 个停放"
                                if c["loaded_left"] is not None else f"第 {c['cycle']} 轮没等到剖析报告"
                                for c in stuck[:5])
    # 零星留下的不判不过，但写出来：写盘早停了还停着的，不会再自己走。
    # A few leftovers do not fail the check but are listed: with the writes long done, they stay.
    few = [c for c in cycles if c["drain_seconds"] is not None and c["loaded_left"] + c["parked_left"] > 0]
    if few:
        text += "；卸完后零星留下的（加载/停放）：" + "、".join(
            f"第 {c['cycle']} 轮 {c['loaded_left']:.0f}/{c['parked_left']:.0f}" for c in few[:8])
    add("空服回收", text, not slow and not stuck)
    # 每人：视距外加 3 圈的方块，加上撤票后逗留 5 秒、每秒飞过两排留下的十排。
    # Per player: the view plus 3 rings, plus ten rows left behind in the 5 s unload delay.
    side = 2 * (soak.args.view_distance + 3) + 1
    limit = LOADED_FACTOR * soak.args.players * side * (side + 10)
    peaks = [(c["loaded_peak"], c) for c in cycles if c.get("loaded_peak")]
    over = [(n, c) for n, c in peaks if n > limit]
    text = f"同时最多加载 {max((n for n, _ in peaks), default=0):.0f} 个，这些人的视野加尾迹约 {limit // LOADED_FACTOR} 个"
    if over:
        text += "；卸载跟不上，离开很久的区块还占着：" + "、".join(
            f"第 {c['cycle']} 轮在线 {c['play_seconds']} 秒到 {n:.0f} 个" for n, c in over[:5])
    add("在线时卸载", text, not over)
    leaks = []
    for session in soak.sessions:
        rows = [c for c in cycles if c["session"] == session["session"]][1:]
        for key, name, limit in (("threads", "线程", 10), ("open_files", "文件描述符", 20)):
            values = [c[key] for c in rows if c.get(key)]
            # 区域文件缓存填满 256 个之前本来就会涨；超过它加上其余句柄还涨才算漏。
            # The region-file cache fills up to 256 by design; only growth past that
            # plus the other descriptors is a leak.
            if key == "open_files" and values and values[-1] <= REGION_FILE_CACHE + 64:
                continue
            if len(values) >= 2 and values[-1] - values[0] > limit:
                leaks.append(f"第 {session['session']} 次开服{name} {values[0]} → {values[-1]}")
    most = max((c.get("open_files_playing") or 0 for c in cycles), default=0)
    add("线程和文件", "；".join(leaks) or f"空服时的线程数、文件描述符数没有上涨；在线时最多打开 {most} 个文件", not leaks)
    add("日志错误", "没有 ERROR、panic")
    crashes = [p.name for p in (soak.directory / "crash-reports").glob("*")]
    add("崩溃报告", "、".join(crashes) or "没有", not crashes)
    saves = [c["save_all_seconds"] for c in cycles if c.get("save_all_seconds") is not None]
    auto = sum(bool(c.get("autosaved")) for c in cycles)
    add("存盘", f"save-all {len(saves)} 次，最长 {max(saves, default=0):.1f} 秒；"
        + (f"在线时自动存盘 {auto} 轮" if auto else "这次没有长到能等到自动存盘"))
    tps = [c["tps"] for c in cycles if c.get("tps") is not None]
    load = max((c["load_1min"] for c in cycles), default=0)
    add("TPS", f"中位 {statistics.median(tps):.2f}，最低一轮 {min(tps):.2f}（1 分钟负载最高 {load:.0f}，"
        f"{os.cpu_count()} 核）" if tps else "没有数据",
        bool(tps) and statistics.median(tps) >= 19.5 and min(tps) >= 18)
    lag = [s for s in soak.sessions if "lag_ms_max" in s]
    worst, total = max((s["lag_ms_max"] for s in lag), default=0), sum(s["lag_ms_total"] for s in lag)
    played = sum(c["play_seconds"] for c in cycles) * 1000 or 1
    # 主控落后一刻（50 毫秒）就会打 Can't keep up，几十毫秒的不算；官方要落后 2 秒才打。
    # The master logs from 50 ms behind; the official server only from 2 s.
    add("卡顿", f"Can't keep up {sum(s['lag_lines'] for s in lag)} 条，最长 {worst} 毫秒，合计 {total / 1000:.1f} 秒"
        f"（在线时间的 {100 * total / played:.2f}%）", worst < 2000 and total < played * 0.01)
    add("玩家连接", f"反复进出 {sum(c['churn_joins'] for c in cycles)} 人次，没有进不来或中途掉线")
    add("控制台命令", "每轮 9 条常用命令都有正常回话")
    add("存档内容", "标记箱子、盔甲架、玩家位置每次重进和重启后都对得上")
    stops = [s["stop"]["seconds"] for s in soak.sessions if "stop" in s]
    add("关服", f"{len(stops)} 次退出码都是 0，最长 {max(stops, default=0):.1f} 秒")
    world, backup = extra.get("world"), extra.get("backup")
    if world:
        add("存档文件", f"{world['chunks']} 个区块，抽查 {world['sampled']} 个都能解压、坐标正确")
    if backup and "verify_seconds" in backup:
        add("备份", f"备份 {backup['size_mib']:.0f} MiB 用 {backup['backup_seconds']} 秒，校验通过")
    for name in list(failed):
        add(name, "")
    return checks, numbers


def table(cycles, sessions):
    out = ["轮  开服  类型    在线秒  空服MiB  活数据MiB  峰值MiB  峰值RSS    TPS  最长一刻ms  最多加载  卸完秒  新区块  save-all秒"]
    for c in cycles:
        if "valley_mib" not in c:
            continue
        show = lambda key, form: form.format(c[key]) if c.get(key) is not None else "-"  # noqa: E731
        out.append(f"{c['cycle']:>2}  {c['session']:>4}  {KINDS[c['kind']]}  {c['play_seconds']:>6}  "
                   f"{show('valley_mib', '{:.0f}'):>7}  {show('live_mib', '{:.1f}'):>9}  "
                   f"{show('peak_mib', '{:.0f}'):>7}  {show('peak_rss_mib', '{:.0f}'):>7}  {show('tps', '{:.2f}'):>5}  "
                   f"{show('mspt_max', '{:.0f}'):>10}  {show('loaded_peak', '{:.0f}'):>8}  "
                   f"{show('drain_seconds', '{:.0f}'):>6}  {c['new_chunks']:>6}  {show('save_all_seconds', '{:.1f}'):>10}")
    out.append("")
    for s in sessions:
        if "stop" in s:
            out.append(f"第 {s['session']} 次开服：{s['start_seconds']} 秒可连接，起始 {s['start_memory_mib']:.0f} MiB；"
                       f"{s['stop_while']}关服 {s['stop']['seconds']} 秒，退出码 {s['stop']['exit_code']}")
    return "\n".join(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0],
                                     formatter_class=argparse.ArgumentDefaultsHelpFormatter)
    parser.add_argument("--bamboo-bin", type=Path, default=REPO / "target/release/bamboo", help="服务端程序")
    parser.add_argument("--loadtest-bin", type=Path, default=REPO / "target/release/bamboo-loadtest",
                        help="假玩家程序")
    parser.add_argument("--minutes", type=float, default=45, help="大约跑多久；备份和校验另算")
    parser.add_argument("--players", type=int, default=10, help="同时在线人数")
    parser.add_argument("--port", type=int, default=26100, help="只监听 127.0.0.1")
    parser.add_argument("--results", type=Path, required=True, help="结果目录，不能已有内容")
    parser.add_argument("--play-seconds", type=int, help="每轮在线多久（缺省 75；总时长不到 10 分钟时 35）")
    parser.add_argument("--restart-every", type=int, help="每几轮重启一次（缺省 5；不到 10 分钟时 1）")
    parser.add_argument("--empty-seconds", type=int, default=120,
                        help="空服多久暂停；服务端缺省 60，这里放长是为了等到区块卸完再量内存")
    parser.add_argument("--view-distance", type=int, default=10, help="服务端和假玩家的视距")
    parser.add_argument("--open-files", type=int,
                        help="服务端的文件描述符软上限（缺省不改；macOS 终端和访达给的是 256，Linux 多为 1024）")
    parser.add_argument("--keep", action="store_true", help="通过了也保留临时服务器目录")
    args = parser.parse_args()
    short = args.minutes < 10
    args.play_seconds = args.play_seconds or (35 if short else 75)
    args.restart_every = args.restart_every or (1 if short else 5)
    if args.play_seconds < 30 or args.empty_seconds < 40 or args.players < 1:
        parser.error("--play-seconds 至少 30，--empty-seconds 至少 40（缓存空闲 30 秒才释放），--players 至少 1")
    if args.open_files and args.open_files < 64:
        parser.error("--open-files 至少 64")
    for name in ("bamboo_bin", "loadtest_bin"):
        path = getattr(args, name).resolve()
        if not os.access(path, os.X_OK):
            parser.error(f"没有这个程序：{path}")
        setattr(args, name, path)
    results = args.results.resolve()
    results.mkdir(parents=True, exist_ok=True)
    if any(results.iterdir()):
        parser.error(f"结果目录里已有内容：{results}")
    with socket.socket() as probe:
        probe.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            probe.bind(("127.0.0.1", args.port))
        except OSError:
            parser.error(f"端口 {args.port} 已被占用")

    directory = Path(tempfile.mkdtemp(prefix="bamboo-soak-"))
    properties = {**PROPERTIES, "view-distance": args.view_distance, "max-players": args.players + 10,
                  "pause-when-empty-seconds": args.empty_seconds}
    (directory / "server.properties").write_text("".join(f"{k}={v}\n" for k, v in properties.items()))
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(2))
    soak = Soak(args, directory, results)
    soak.log(f"服务器目录 {directory}，结果目录 {results}")
    extra, finished = {}, False
    try:
        extra = soak.run()
        finished = True
    except SoakError as error:
        if not soak.cycles:
            print(f"没跑成：{error}", file=sys.stderr)
            soak.abort()
            print(f"服务器目录留在 {directory}", file=sys.stderr)
            return 2
        soak.fail("运行", f"第 {len(soak.cycles)} 轮中断：{error}")
        server = soak.server
        soak.abort()
        if server:
            soak.scan_log(server)
    finally:
        soak.abort()

    checks, numbers = judge(soak, extra)
    passed = finished and all(c["passed"] for c in checks)
    warnings = {}
    for session in soak.sessions:
        for text, count in session.get("other_warnings", {}).items():
            warnings[text] = warnings.get(text, 0) + count
    report = {
        "passed": passed, "checks": checks, "memory": numbers, "cycles": soak.cycles,
        "sessions": soak.sessions, "notes": soak.notes, "other_warnings": warnings, **extra,
        "seconds": round(time.monotonic() - soak.began), "machine": {
            "system": platform.platform(), "cpus": os.cpu_count()},
        "options": {k: str(v) if isinstance(v, Path) else v for k, v in vars(args).items()},
    }
    (results / "soak.json").write_text(json.dumps(report, ensure_ascii=False, indent=1) + "\n")
    lines = [table(soak.cycles, soak.sessions), ""]
    lines += [f"[{'通过' if c['passed'] else '不过'}] {c['name']}：{c['detail']}" for c in checks]
    lines += [f"[提醒] {note}" for note in soak.notes]
    lines += [f"[提醒] 没见过的 WARN × {n}：{text}" for text, n in warnings.items()]
    lines += ["", f"结论：{'通过' if passed else '不通过'}（{report['seconds'] / 60:.0f} 分钟）"]
    if passed and not args.keep:
        shutil.rmtree(directory, ignore_errors=True)
    else:
        lines.append(f"服务器目录留在 {directory}，看完自己删")
    text = "\n".join(lines)
    (results / "summary.txt").write_text(text + "\n")
    print("\n" + text)
    return 0 if passed else 1


if __name__ == "__main__":
    sys.exit(main())
