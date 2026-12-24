#!/usr/bin/env python3
"""平常生存服的混合负载：几十名玩家分在几十处，每处是一种常见的基地。

先建一次地图存成模板，以后每次从模板的副本起服，负载可重放：

  typical-day.py build --dir <目录> --bamboo <bamboo> --loadtest <bamboo-loadtest>
  typical-day.py run   --dir <目录> --bamboo <bamboo> --loadtest <bamboo-loadtest> --out <结果目录>

服务端是正式的可执行文件，配置全是缺省值（只改端口、离线登录、种子、白名单）。地形是真实生成的，
每处基地在 y=70 平出 65×65 格。六种基地轮着来：交易大厅、刷铁机和牧场、耕地和蜜蜂、暗室刷怪塔、
漏斗和熔炉、自由走动的小村庄。玩家走走停停、挖了又填、隔一会儿开箱子；另有几名侦察兵飞着跑图。

run 加 --commands 时每刻再跑十条选实体的命令（装了数据包、摆了命令方块时钟的服）：function 放在
`#minecraft:tick` 里，blocks 是第一处基地上十个循环命令方块，console 每 50 毫秒从控制台发一遍
（--every 20 改成每秒一遍）。
"""
# A typical survival server: a few dozen players at a few dozen bases, one common kind each. `build`
# makes the map once; every `run` starts from a copy of it, so the load can be replayed.
import argparse, ctypes, json, re, shutil, signal, struct, subprocess, sys, threading, time
from pathlib import Path

Y = 70          # 脚的高度 / feet height
HALF = 32       # 平台半宽 / half width of a base
SPACING = 40    # 两处相隔的区块 / chunks between bases


def spiral(n):
    """和 `bot::spiral_cell` 一样的方形螺旋。"""
    n -= 1
    ring = 1
    while n >= 8 * ring:
        n -= 8 * ring
        ring += 1
    side, k = 2 * ring, n % (2 * ring)
    return [(ring, -ring + 1 + k), (ring - 1 - k, ring), (-ring, ring - 1 - k),
            (-ring + 1 + k, -ring)][n // side]


def center(spot):
    x, z = spiral(spot + 1)
    return x * SPACING * 16 + 8, z * SPACING * 16 + 8


def base(spot):
    """一处基地的控制台命令。"""
    cx, cz = center(spot)
    out = []

    def at(x, y, z):
        return f"{cx + x} {Y + y} {cz + z}"

    def fill(x0, y0, z0, x1, y1, z1, block, mode=""):
        out.append(f"fill {at(x0, y0, z0)} {at(x1, y1, z1)} {block} {mode}".strip())

    def put(x, y, z, block):
        out.append(f"setblock {at(x, y, z)} {block}")

    def summon(kind, x, y, z, nbt=""):
        out.append(f"summon {kind} {cx + x}.5 {Y + y} {cz + z}.5 {nbt}".strip())

    def ground():
        for x0 in range(-HALF, HALF, 32):
            for z0 in range(-HALF, HALF, 32):
                x1, z1 = x0 + 31, z0 + 31
                fill(x0, 0, z0, x1, 30, z1, "air")
                fill(x0, -8, z0, x1, -5, z1, "stone")
                fill(x0, -4, z0, x1, -2, z1, "dirt")
                fill(x0, -1, z0, x1, -1, z1, "grass_block")

    def cells(x0, z0, columns, rows):
        """一格一个的村民，脚边是工作方块。"""
        jobs = ["composter", "lectern", "smithing_table", "fletching_table", "cartography_table",
                "loom", "stonecutter", "blast_furnace", "smoker", "barrel"]
        fill(x0, 0, z0, x0 + 2 * columns, 1, z0 + 2 * rows, "glass")
        for i in range(columns):
            for j in range(rows):
                x, z = x0 + 1 + 2 * i, z0 + 1 + 2 * j
                fill(x, 0, z, x, 1, z, "air")
                put(x, -1, z, jobs[(i + j) % len(jobs)])
                summon("villager", x, 0, z)

    def beds(x0, y, z0, n):
        for i in range(n):
            put(x0 + 2 * i, y, z0, "white_bed[part=foot,facing=south]")
            put(x0 + 2 * i, y, z0 + 1, "white_bed[part=head,facing=south]")

    def hall():
        cells(12, -20, 8, 8)
        beds(12, 0, 0, 8)
        for i in range(8):
            summon("item_frame", 28, 0, -20 + i, "{Facing:4b,Item:{id:\"paper\",count:1}}")
        summon("cat", -10, 0, 10)
        summon("wolf", -10, 0, 12)

    def iron_and_ranch():
        # 三个村民看得见僵尸，隔着墙；傀儡刷在顶上。
        fill(14, 10, -20, 30, 10, -4, "stone")
        fill(18, 11, -16, 26, 13, -8, "stone", "hollow")
        fill(22, 11, -16, 22, 13, -8, "stone")
        put(22, 12, -12, "air")
        beds(19, 11, -15, 2)
        beds(19, 11, -10, 1)
        for z in (-13, -12, -11):
            summon("villager", 20, 11, z)
        summon("zombie", 24, 11, -12, "{PersistenceRequired:1b,CustomName:\"z\"}")
        fill(-30, 0, -30, -10, 0, -10, "oak_fence", "outline")
        fill(-20, 0, -29, -20, 0, -11, "oak_fence")
        fill(-29, 0, -20, -11, 0, -20, "oak_fence")
        for i in range(48):
            kind = ["cow", "sheep", "pig", "chicken"][i % 4]
            summon(kind, [-26, -26, -15, -15][i % 4] + i % 3, 0, [-26, -15, -26, -15][i % 4] + i // 16)

    def farm():
        for k in range(3):
            x0 = 10
            z0 = -28 + 10 * k
            fill(x0, -1, z0, x0 + 18, -1, z0 + 8, "farmland[moisture=7]")
            fill(x0, 0, z0, x0 + 18, 0, z0 + 8, ["wheat", "carrots", "potatoes"][k] + "[age=2]")
            fill(x0, 0, z0 + 4, x0 + 18, 0, z0 + 4, "air")
            fill(x0, -1, z0 + 4, x0 + 18, -1, z0 + 4, "water")
        for i in range(6):
            summon("villager", 9, 0, -26 + 4 * i, "{VillagerData:{profession:farmer,level:2,type:plains}}")
            put(8, 0, -26 + 4 * i, "composter")
        beds(8, 0, 6, 6)
        fill(-28, 0, -28, -12, 0, -12, "poppy")
        for i in range(4):
            put(-28 + 4 * i, 1, -10, "beehive[honey_level=0]")
            for j in range(3):
                summon("bee", -26 + 4 * i, 1, -20 + 2 * j)
        fill(-28, 0, 12, -12, 0, 12, "sugar_cane")
        fill(-28, -1, 13, -12, -1, 13, "water")

    def tower():
        # 四层暗室，怪从中间的井掉下去，井底是漏斗。
        fill(10, 14, -30, 30, 30, -10, "stone", "hollow")
        for level in range(1, 4):
            fill(11, 14 + 4 * level, -29, 29, 14 + 4 * level, -11, "stone")
        fill(19, 1, -21, 21, 29, -19, "air")
        for x in range(18, 23):
            for z in (-22, -18):
                fill(x, 0, z, x, 13, z, "stone")
        for z in range(-22, -17):
            for x in (18, 22):
                fill(x, 0, z, x, 13, z, "stone")
        for x in range(19, 22):
            for z in range(-21, -18):
                put(x, -2, z, "chest")
                put(x, -1, z, "hopper[facing=down]")
        put(-20, 1, -20, "spawner{SpawnData:{entity:{id:\"zombie\"}}}")
        fill(-24, 0, -24, -16, 4, -16, "cobblestone", "outline")

    def storage():
        items = ["cobblestone", "iron_ingot", "gold_ingot", "bread", "string", "bone", "arrow", "sand"]
        for lane in range(8):
            z = -28 + 4 * lane
            slots = ",".join(f"{{Slot:{s}b,id:\"{items[(lane + s) % 8]}\",count:64}}" for s in range(27))
            put(10, 2, z, f"chest{{Items:[{slots}]}}")
            for x in range(10, 22):
                put(x, 1, z, "hopper[facing=east]")
            put(22, 1, z, "chest")
            put(24, 2, z, f"hopper[facing=down]{{Items:[{{Slot:0b,id:\"raw_iron\",count:64}}]}}")
            put(24, 1, z, "furnace[facing=south]{Items:[{Slot:1b,id:\"coal\",count:64}]}")
            put(24, 0, z, "hopper[facing=down]")
            put(24, -1, z, "chest")
        # 一架和电梯一样来回跳的时钟，和一片散着的掉落物。
        put(-20, 0, -20, "observer[facing=east]")
        put(-19, 0, -20, "observer[facing=west]")
        fill(-24, 0, -20, -21, 0, -20, "redstone_wire")
        for i in range(48):
            summon("item", -28 + 2 * (i % 8), 0, 12 + 2 * (i // 8),
                   f"{{Item:{{id:\"{items[i % 8]}\",count:1}},Age:-32768s}}")

    def village():
        for i in range(12):
            x, z = [-24, -12, 12, 24][i % 4], [-24, 12, 24][i // 4]
            fill(x - 3, 0, z - 3, x + 3, 4, z + 3, "oak_planks", "hollow")
            fill(x, 0, z + 3, x, 1, z + 3, "air")
            put(x, 0, z + 3, "oak_door[half=lower,facing=south]")
            put(x, 1, z + 3, "oak_door[half=upper,facing=south]")
            put(x + 1, 3, z, "wall_torch[facing=west]")
            beds(x - 2, 0, z - 2, 2)
            put(x + 2, 0, z, ["composter", "lectern", "loom", "barrel"][i % 4])
            for k in range(2):
                summon("villager", x, 0, z + k)
        put(0, 0, 8, "bell")
        summon("iron_golem", 6, 0, 8)

    ground()
    for x in range(-24, 25, 12):
        for z in range(-24, 25, 12):
            put(x, 0, z, "torch")
    [hall, iron_and_ranch, farm, tower, storage, village][spot % 6]()
    fill(-9, 0, -7, 9, 3, 7, "air")
    for side in (-4, 4):
        put(side, -1, 0, "chest{Items:[{Slot:0b,id:\"bread\",count:16},{Slot:5b,id:\"torch\",count:64}]}")
    return out


class Usage(ctypes.Structure):
    # rusage_info_v6：16 字节 uuid 之后全是 u64。 / A 16-byte uuid, then u64 fields only.
    _fields_ = [("uuid", ctypes.c_uint8 * 16), ("v", ctypes.c_uint64 * 64)]


def usage(pid):
    """累计的 CPU 秒、指令、周期；性能核上的 CPU 秒和周期、耗电焦耳只有 macOS 14 起才有。

    空闲得多了，系统会降频、把线程挪到能效核，同样的活 CPU 秒反而变多：比改前改后先看周期和耗电。
    """
    if sys.platform != "darwin":
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        return {"cpu": (int(fields[11]) + int(fields[12])) / 100}
    info = Usage()
    ctypes.CDLL(None).proc_pid_rusage(pid, 6, ctypes.byref(info))
    v, second = info.v, 125 / 3 / 1e9  # Apple 芯片的 mach 时间一格是 125/3 纳秒
    return {"cpu": (v[0] + v[1]) * second, "instructions": v[29], "cycles": v[30],
            "p_cpu": (v[36] + v[37]) * second, "p_cycles": v[39],
            "joules": v[40] / 1e9}


def threads(pid):
    """按线程名（去掉编号）合计的 CPU 秒，只有 macOS 有。"""
    if sys.platform != "darwin":
        return {}
    call, out = ctypes.CDLL(None).proc_pidinfo, {}
    ids, info = (ctypes.c_uint64 * 512)(), ctypes.create_string_buffer(112)
    for index in range(call(pid, 6, ctypes.c_uint64(0), ids, ctypes.sizeof(ids)) // 8):
        if call(pid, 5, ctypes.c_uint64(ids[index]), info, 112) == 112:
            user, system = struct.unpack_from("<QQ", info.raw)
            name = re.sub(r"[-0-9]+$", "", info.raw[48:].split(b"\0")[0].decode(errors="replace"))
            out[name] = out.get(name, 0) + (user + system) / 1e9
    return out


class Server:
    def __init__(self, bamboo, directory, log, env):
        import os
        self.lines = []
        self.process = subprocess.Popen(
            [bamboo, "--server-dir", str(directory)], cwd=directory, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1,
            env={**os.environ, "BAMBOO_PROFILE": "10", **env})
        self.log = open(log, "w")
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.process.stdout:
            self.lines.append((time.monotonic(), line))
            self.log.write(line)
            self.log.flush()

    def send(self, *lines):
        self.process.stdin.write("".join(line + "\n" for line in lines))
        self.process.stdin.flush()

    def wait(self, text, timeout):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if any(text in line for _, line in self.lines):
                return
            if self.process.poll() is not None:
                break
            time.sleep(0.2)
        raise SystemExit(f"server never said {text!r}")

    def stop(self):
        if self.process.poll() is not None:
            return
        self.send("stop")
        try:
            self.process.wait(120)
        except subprocess.TimeoutExpired:
            self.process.kill()


def properties(args):
    keys = {"server-port": args.port, "server-ip": "127.0.0.1", "online-mode": "false",
            "white-list": "false", "enforce-whitelist": "false", "level-seed": 20261116,
            "max-players": 200, "spawn-protection": 0, "enable-query": "false",
            "enable-rcon": "false", "allow-flight": "true", "management-server-enabled": "false"}
    return "".join(f"{k}={v}\n" for k, v in keys.items())


def bots(args, out, duration):
    common = [args.loadtest, "--addr", f"127.0.0.1:{args.port}", "--duration", str(duration),
              "--ramp", "8", "--client-view-distance", "10"]
    window = ["--window", f"{duration - args.window - 2},{duration - 2}"]
    live = [*common, "--bots", str(args.bots), "--pattern", "live", "--json", f"{out}/live.json", *window]
    scouts = [*common, "--bots", str(args.scouts), "--pattern", "fly", "--layout", "spread", "--speed",
              "12", "--name-prefix", "Scout", "--json", f"{out}/scouts.json", *window]
    groups = [live] + ([scouts] if args.scouts else [])
    return [subprocess.Popen(c, stdout=open(f"{out}/bots{i}.log", "w"), stderr=subprocess.STDOUT)
            for i, c in enumerate(groups)]


def spots(args):
    return (args.bots + args.per_spot - 1) // args.per_spot


def places(args):
    """每人站回自己的箱子上。"""
    out = []
    for i in range(args.bots):
        x, z = center(i // args.per_spot)
        out.append(f"tp Bot{i:04} {x + (4 if i % args.per_spot % 2 else -4)}.5 {Y} {z}.5")
    return out


def equip(args):
    return ["item replace entity @a[gamemode=survival] hotbar.0 with dirt 64",
            "item replace entity @a[gamemode=survival] hotbar.1 with diamond_shovel"]


def build(args):
    root = Path(args.dir)
    shutil.rmtree(root / "template", ignore_errors=True)
    server_dir = root / "template"
    server_dir.mkdir(parents=True)
    (server_dir / "server.properties").write_text(properties(args))
    server = Server(args.bamboo, server_dir, root / "build.log", {})
    server.wait("listening", 120)
    clients = bots(args, root, 600)
    time.sleep(20)
    for i in range(args.scouts):
        server.send(f"gamemode creative Scout{i:04}")
    for i in range(args.bots):
        x, z = center(i // args.per_spot)
        server.send(f"gamemode creative Bot{i:04}", f"tp Bot{i:04} {x}.5 {Y + 40} {z}.5")
    time.sleep(args.generate)
    for spot in range(spots(args)):
        server.send(*base(spot))
        time.sleep(0.3)
    server.send("say base-done")
    server.wait("base-done", 300)
    server.send(*places(args))
    for i in range(args.bots):
        server.send(f"gamemode survival Bot{i:04}",
                    f"effect give Bot{i:04} resistance infinite 4 true",
                    f"effect give Bot{i:04} saturation infinite 0 true")
    server.send(*equip(args))
    time.sleep(60)
    if args.age:
        # 新地形里的海带、洞穴藤蔓要长几个小时才停。随机刻加快一百倍，几分钟长成老地图。
        # Kelp and cave vines on new terrain keep growing for hours; speed random ticks up
        # a hundredfold to get an old map in minutes.
        server.send("gamerule random_tick_speed 300")
        time.sleep(args.age)
        server.send("gamerule random_tick_speed 3")
        time.sleep(10)
    server.send("save-all flush")
    time.sleep(5)
    for client in clients:
        client.send_signal(signal.SIGTERM)
    server.stop()


TIMES = {"day": 1500, "night": 14000}

# 选中的从没有、几个到几百个。 / From none and a few to hundreds selected.
COMMANDS = [
    "execute as @e[type=cow,tag=nobody] at @s run particle flame ~ ~1 ~",
    "execute as @e[type=iron_golem] at @s run particle flame ~ ~1 ~",
    "execute as @e[type=villager] at @s run particle flame ~ ~1 ~",
    "execute as @a at @s if entity @e[type=!player,distance=..5] run effect give @s speed 5 0 true",
    "kill @e[type=item,tag=trash]",
    "execute if entity @e[type=villager] run scoreboard players set #any wide 1",
    "scoreboard players set @e[type=cow] wide 1",
    "tag @e[type=cow] add seen",
    "execute as @e[type=iron_golem] at @s run tp @s ~ ~ ~",
    "execute store result score #health wide run data get entity @e[type=cow,limit=1] Health",
]


def install_pack(world):
    pack = world / "datapacks" / "wide"
    for path, text in {
        "pack.mcmeta": '{"pack":{"description":"wide","min_format":121,"max_format":121}}',
        "data/wide/function/tick.mcfunction": "\n".join(COMMANDS) + "\n",
        "data/minecraft/tags/function/tick.json": '{"values":["wide:tick"]}',
    }.items():
        (pack / path).parent.mkdir(parents=True, exist_ok=True)
        (pack / path).write_text(text)


def command_blocks():
    x, z = center(0)
    lines = [line.replace('"', '\\"') for line in COMMANDS]
    return [f'setblock {x + 2 * i} {Y + 25} {z} repeating_command_block'
            f'{{auto:1b,TrackOutput:0b,Command:"{line}"}}' for i, line in enumerate(lines)]


def type_commands(server, every, stop):
    """每 `every` 刻从控制台发一遍。 / Type them on the console every `every` ticks."""
    due = time.monotonic()
    while not stop.is_set() and server.process.poll() is None:
        server.send(*COMMANDS)
        due += 0.05 * every
        stop.wait(max(0, due - time.monotonic()))


def run(args):
    root, out = Path(args.dir), Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    live = root / f"live-{args.port}"
    shutil.rmtree(live, ignore_errors=True)
    # APFS 上是写时复制，不占地方。
    if subprocess.call(["cp", "-cR", str(root / "template"), str(live)], stderr=subprocess.DEVNULL):
        shutil.copytree(root / "template", live, dirs_exist_ok=True)
    (live / "server.properties").write_text(properties(args))
    if args.commands == "function":
        install_pack(live / "world")
    # 控制台的命令每个分叉回一行，一秒上万行；不写日志，量的才是命令本身。
    # Every fork of a console command answers with a line, ten thousand a second; keep them out
    # of the log so that the commands themselves are measured.
    quiet = {"RUST_LOG": "info,mc_bamboo_game::command::feedback=warn"}
    server = Server(args.bamboo, live, out / "server.log", quiet if args.commands == "console" else {})
    result, quit_typing = {}, threading.Event()
    try:
        server.wait("listening", 120)
        duration = args.settle + args.window + 4
        clients = bots(args, out, duration)
        time.sleep(12)
        server.send(f"time set {TIMES[args.time]}", *equip(args), *places(args),
                    *[f"gamemode creative Scout{i:04}" for i in range(args.scouts)])
        if args.commands:
            server.send("scoreboard objectives add wide dummy")
        if args.commands == "blocks":
            server.send(*command_blocks())
        if args.commands == "console":
            threading.Thread(target=type_commands, args=(server, args.every, quit_typing),
                             daemon=True).start()
        time.sleep(args.settle - 12)
        if args.autosave:
            # 间隔按 300 秒算，刻速一降就提前到 300 刻以后；调回来不会再推迟。
            # The interval is 300 seconds of ticks: a lower rate pulls it in to 300 ticks from
            # now, and going back to 20 does not push it out again.
            server.send("tick rate 1", "tick rate 20")
        if args.sample:
            sampler = subprocess.Popen(["/usr/bin/sample", str(server.process.pid), str(args.window - 4),
                                        "4", "-mayDie", "-file", str(out / "sample.txt")],
                                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        before, began = usage(server.process.pid), time.monotonic()
        busy = threads(server.process.pid)
        time.sleep(args.window)
        after, ended = usage(server.process.pid), time.monotonic()
        span = ended - began
        busy = {name: round((seconds - busy.get(name, 0)) / span, 4)
                for name, seconds in threads(server.process.pid).items()}
        quit_typing.set()
        if server.process.poll() is not None:
            raise SystemExit(f"the server died during the run, see {out / 'server.log'}")
        # 数实体要把全部实体看一遍，等窗口里最后一份报告出完再数，免得那一刻算进去。
        # Counting looks at every entity. Wait for the last report of the window, or that tick
        # ends up in it.
        time.sleep(1.5)
        server.send("list", "execute if entity @e", *[f"execute if entity @e[type={k}]" for k in
                    ("villager", "item", "zombie", "skeleton", "creeper", "spider", "cow", "bat", "bee")])
        time.sleep(2)
        if args.sample:
            sampler.wait(120)
        for client in clients:
            client.wait(60)
        used = {k: (after[k] - before[k]) / span for k in before}
        result = {"cpu_cores": used["cpu"]}
        if "cycles" in used:
            result |= {"minstr_per_tick": used["instructions"] / 20e6,
                       "mcycles_per_tick": used["cycles"] / 20e6,
                       "p_core_share": used["p_cpu"] / used["cpu"],
                       "p_core_ghz": used["p_cycles"] / used["p_cpu"] / 1e9,
                       "watts": used["joules"]}
        result |= {
                  "threads": dict(sorted(busy.items(), key=lambda item: -item[1])),
                  **summarize(server.lines, began, ended)}
    finally:
        quit_typing.set()
        server.stop()
        shutil.rmtree(live, ignore_errors=True)
    (out / "result.json").write_text(json.dumps(result, indent=1))
    print(json.dumps({k: v for k, v in result.items() if k != "phases"}))


def summarize(lines, began, ended):
    """窗口里的剖析报告：主控整刻、各岛忙碌时间、各岛每刻的阶段合计。"""
    text = [line for at, line in lines if began + 9.5 <= at <= ended + 1]
    ticks = [m for m in (re.search(r"tick_total\s+samples=(\d+)\s+mean=\s*([\d.]+).*?p99=\s*([\d.]+)"
                                   r"\s+max=\s*([\d.]+)", line) for line in text) if m]
    island = [m for m in (re.search(r"island (\d+)\s+.*?ticks=(\d+) tps=([\d.]+) busy mean=([\d.]+) "
                                    r"p50=([\d.]+) p99=([\d.]+)", line) for line in text) if m]
    out = {}
    if ticks:
        n = sum(int(m[1]) for m in ticks)
        out["tps"] = n / len(ticks) / 10  # 每 10 秒一份报告 / one report every 10 seconds
        out["master_mean"] = sum(int(m[1]) * float(m[2]) for m in ticks) / n
        out["master_p99"] = max(float(m[3]) for m in ticks)
        out["master_max"] = max(float(m[4]) for m in ticks)
    for name in ("storage_candidates", "storage_snapshots", "storage_write_bytes", "storage_encode"):
        rows = [m for m in (re.search(rf"{name}\s+(?:samples|count)=(\d+)\s+mean=\s*([\d.]+)", line)
                            for line in text) if m]
        total = sum(int(m[1]) for m in rows)
        if total:
            out[name] = sum(int(m[1]) * float(m[2]) for m in rows) / total
    if island:
        out["islands"] = len({m[1] for m in island})
        out["island_busy_sum"] = sum(int(m[2]) * float(m[4]) for m in island) / max(len(ticks), 1) / 200
        out["island_mean_worst"] = max(float(m[4]) for m in island)
        out["island_p99_worst"] = max(float(m[6]) for m in island)
        out["tps_min"] = min(float(m[3]) for m in island)
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    parser.add_argument("action", choices=["build", "run"])
    parser.add_argument("--dir", required=True)
    parser.add_argument("--bamboo", required=True)
    parser.add_argument("--loadtest", required=True)
    parser.add_argument("--out", default="typical-day-result")
    parser.add_argument("--port", type=int, default=26381)
    parser.add_argument("--bots", type=int, default=60)
    parser.add_argument("--per-spot", type=int, default=2)
    parser.add_argument("--scouts", type=int, default=3)
    parser.add_argument("--generate", type=int, default=60)
    parser.add_argument("--age", type=int, default=0, help="build: seconds of fast random ticks")
    parser.add_argument("--time", choices=TIMES, default="night")
    parser.add_argument("--settle", type=int, default=60)
    parser.add_argument("--window", type=int, default=40)
    parser.add_argument("--commands", choices=["function", "blocks", "console"],
                        help="run: ten commands that select entities every tick, from there")
    parser.add_argument("--every", type=int, default=1,
                        help="run --commands console: once every this many ticks instead")
    parser.add_argument("--autosave", action="store_true",
                        help="run: an autosave 15 seconds into the window")
    parser.add_argument("--sample", action="store_true")
    args = parser.parse_args()
    args.bamboo, args.loadtest = (str(Path(p).resolve()) for p in (args.bamboo, args.loadtest))
    {"build": build, "run": run}[args.action](args)


main()
