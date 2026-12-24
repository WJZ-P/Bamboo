/**
 * 浏览器预览用的假后端，只在开发模式、而且页面不在 Tauri 里时由 `main.tsx` 动态加载，
 * 生产包里没有这个文件。
 *
 * 它接管 Tauri 的 IPC：`invoke` 的每个命令在这里应答，四个事件按真实后端的节奏推送
 * （状态、玩家进出、每秒一次的性能采样、成批的日志）。地址栏参数可以调场景：
 *
 * - `state=running`：一打开就是运行中；
 * - `players=12`：开场在线人数，最多 500；
 * - `flood=200`：每秒额外灌这么多行日志，用来压虚拟滚动；
 * - `loglevel=trace`：开场的日志级别，带上 DEBUG / TRACE 行；
 * - `fail=1`：点启动会失败，用来看错误提示；
 * - `quiet=1`：不自动进出玩家、不刷日志，截图时画面稳定；
 * - `broken=1`：配置文件写坏了，读不了设置；`problem=failed|unsaved`：上次停得不正常；
 * - `lag=mobs|machines|cpu|past`：正在卡（或刚卡过），看原因的样子；
 * - `plugins=0`：`plugins/` 目录是空的，`plugins=50` 补到 50 个。
 *
 * A fake backend for previewing in a plain browser. `main.tsx` loads it only in
 * development and only outside Tauri, so it never reaches the production bundle.
 */

import { emit } from "@tauri-apps/api/event";
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";

import type {
  BackupInfo,
  LogLevel,
  LogLine,
  RosterChange,
  Rosters,
  MetricsSample,
  PlayerView,
  ServerSettings,
  ServerSnapshot,
} from "../api/bamboo";
import { demoLag } from "./lag";
import { pluginsView, tickPlugins } from "./plugins";

const BAMBOO_VERSION = "0.1.0-beta.2";
const GAME_VERSION = "26.3";
const PROTOCOL_VERSION = 777;
const RECENT_LOGS = 10_000;
const RECENT_METRICS = 60;
const MIB = 1024 ** 2;
const GIB = 1024 ** 3;

const params = new URLSearchParams(window.location.search);
const numberParam = (name: string, fallback: number) => {
  const value = Number(params.get(name));
  return params.has(name) && Number.isFinite(value) ? value : fallback;
};

const DEFAULTS: ServerSettings = {
  serverDirectory: "/Users/steve/Library/Application Support/com.wjz.bamboo/server",
  host: "0.0.0.0",
  port: 25565,
  levelName: "world",
  motd: "A Minecraft Server",
  maxPlayers: 20,
  viewDistance: 10,
  gameMode: "survival",
  forceGameMode: false,
  difficulty: "easy",
  hardcore: false,
  whiteList: false,
  spawnProtection: 16,
  allowFlight: false,
  simulationDistance: 10,
  playerIdleTimeout: 0,
  prePlayTimeoutSeconds: 30,
  maxPrePlayConnections: 256,
  keepAliveSeconds: 15,
  compressionThreshold: 256,
  onlineMode: true,
  preventProxyConnections: false,
  enforceSecureProfile: true,
  forwarding: "off",
  forwardingSecret: "",
  levelSeed: "",
  levelType: "normal",
  generateStructures: true,
  generatorSettings: "{}",
  entityThreads: 0,
  maxEntityCollisions: 8,
  mobThrottleDistance: 32,
  mobSleepDistance: 64,
  chunkWorkerThreads: 0,
  spawnPerPlayerCap: true,
  backupIntervalHours: 24,
  backupKeep: 3,
  logLevel: "info",
};

const CPU_COUNT = navigator.hardwareConcurrency || 8;

const NAMES = [
  "Zhuzi",
  "PandaRoll",
  "Lapis_Lin",
  "OakLog42",
  "Miner_Wu",
  "EnderTea",
  "RedstoneLi",
  "Bao_Zi",
  "SkyBridge",
  "Mooncake",
  "TorchBug",
  "FernGully",
  "Cobble_Q",
  "NightOwl_7",
  "DeepslateDan",
  "MossyMeng",
  "Kelp_Forest",
  "AmethystYu",
  "GlowSquid9",
  "HoneyBlock",
  "IronGolem_X",
  "Sapling",
  "QuartzQi",
  "Wheat_Farm",
];

/** 固定种子的伪随机数：同一个名字每次都得到同一个 UUID。 */
function seeded(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (state * 1664525 + 1013904223) >>> 0;
    return state / 2 ** 32;
  };
}

function uuidFor(name: string) {
  let seed = 2166136261;
  for (const char of name) {
    seed = Math.imul(seed ^ char.charCodeAt(0), 16777619);
  }
  const random = seeded(seed);
  const hex = (count: number) =>
    Array.from({ length: count }, () => Math.floor(random() * 16).toString(16)).join("");
  return `${hex(8)}-${hex(4)}-4${hex(3)}-a${hex(3)}-${hex(12)}`;
}

const pick = <T>(items: readonly T[]) => items[Math.floor(Math.random() * items.length)];

// ---------------------------------------------------------------- 状态

let settings: ServerSettings = { ...DEFAULTS };
let running = false;
const defaultPluginsDir = "/Bamboo/plugins";
let pluginsDir = defaultPluginsDir;
let startedAtMs: number | null = null;
let players: PlayerView[] = [];
let nextLogId = 1;
const recentLogs: LogLine[] = [];
const backups: BackupInfo[] = [{
  name: "bamboo-1766000000000-0f3c.zip",
  world: "old-survival",
  size: 87 * 1024 ** 2,
  createdAtMs: Date.now() - 86_400_000 * 3,
}];
let pendingLogs: LogLine[] = [];
const recentMetrics: MetricsSample[] = [];
let cpu = 0.4;
let memory = 96 * MIB;
/** 开发重启的次数，演示数据里 greeter 的版本号跟着变，看得出「新代码生效」。 */
let generation = 0;

/** 上次停得不正常：`problem=failed`、`problem=unsaved` 一开场就带着。 */
let problem = (params.get("problem") as ServerSnapshot["problem"]) ?? null;
/** `broken=1`：两份配置文件都写坏了，读不了设置。 */
let broken = params.has("broken") ? ["server.properties", "bamboo.toml"] : [];

const who = (name: string) => ({ id: uuidFor(name), name });
const rosters: Rosters = {
  whitelistOn: false,
  operators: [{ ...who("Steve"), level: 4 }, { ...who("Helper"), level: 2 }],
  whitelist: ["Steve", "Alex", "Old_Friend"].map(who),
  bans: [
    { ...who("Griefer99"), reason: "拆别人的房子", expiresAtMs: null, source: "Server" },
    { ...who("Spammer"), reason: null, expiresAtMs: Date.now() + 86_400_000 * 3, source: "Steve" },
  ],
  ipBans: [{ ip: "203.0.113.7", reason: "机器人", expiresAtMs: null, source: "Server" }],
};

async function changeRoster(change: RosterChange | null): Promise<Rosters> {
  await new Promise((resolve) => window.setTimeout(resolve, 120));
  if (!change) return structuredClone(rosters);
  if (!running) throw "服务器没有在运行，启动之后才能改名单。";
  if (change.name === "Nobody") {
    throw "找不到叫「Nobody」的正版玩家。请检查拼写；拼写没错的话，可能是现在连不上 Mojang。";
  }
  if (change.list === "ipBans") {
    rosters.ipBans = rosters.ipBans.filter((ban) => ban.ip !== change.ip);
    return structuredClone(rosters);
  }
  const name = change.name ?? players.find((player) => player.uuid === change.id)?.name ?? "";
  const entry = { id: change.id ?? uuidFor(name), name };
  const others = <T extends { id: string }>(list: T[]) => list.filter((old) => old.id !== entry.id);
  if (change.list === "operators") {
    rosters.operators = [...others(rosters.operators), ...(change.add ? [{ ...entry, level: 4 }] : [])];
  } else if (change.list === "whitelist") {
    rosters.whitelist = [...others(rosters.whitelist), ...(change.add ? [entry] : [])];
  } else {
    const ban = { ...entry, reason: change.reason ?? null, expiresAtMs: null, source: "Server" };
    rosters.bans = [...others(rosters.bans), ...(change.add ? [ban] : [])];
    if (change.add && players.some((player) => player.uuid === entry.id)) leave(name);
  }
  return structuredClone(rosters);
}

const snapshot = (): ServerSnapshot => ({
  running,
  address: running ? `${settings.host.trim()}:${settings.port}` : null,
  lanAddress: running && settings.host.trim() === "0.0.0.0" ? `192.168.1.20:${settings.port}` : null,
  startedAtMs,
  maxPlayers: running ? settings.maxPlayers : null,
  players,
  problem,
  bambooVersion: BAMBOO_VERSION,
  gameVersion: GAME_VERSION,
  protocolVersion: PROTOCOL_VERSION,
});

function log(level: LogLevel, target: string, message: string) {
  const line: LogLine = { id: nextLogId, timestampMs: Date.now(), level, target, message };
  nextLogId += 1;
  recentLogs.push(line);
  if (recentLogs.length > RECENT_LOGS) {
    recentLogs.shift();
  }
  pendingLogs.push(line);
}

function join(name?: string) {
  const free = NAMES.filter((candidate) => players.every((player) => player.name !== candidate));
  const chosen = name ?? (free.length > 0 ? pick(free) : null);
  if (!running || !chosen || players.length >= settings.maxPlayers) {
    return;
  }
  const player = { name: chosen, uuid: uuidFor(chosen) };
  players = [...players, player];
  log("INFO", "mc_bamboo_server::login", `UUID of player ${player.name} is ${player.uuid}`);
  log("INFO", "mc_bamboo_game::chat", `System chat: ${player.name} joined the game`);
  void emit("bamboo://players", players);
}

function leave(name?: string) {
  const player = name ? players.find((candidate) => candidate.name === name) : pick(players);
  if (!player) {
    return;
  }
  players = players.filter((candidate) => candidate !== player);
  log("INFO", "mc_bamboo_server::players", `System chat: ${player.name} left the game`);
  void emit("bamboo://players", players);
}

const CHATTER: readonly (() => [LogLevel, string, string])[] = [
  () => ["INFO", "mc_bamboo_world::save", "Saving the world: 3 dimensions, 412 dirty chunks"],
  () => ["INFO", "mc_bamboo_world::save", "World saved in 38 ms"],
  () => [
    "INFO",
    "mc_bamboo_server::chat",
    `<${pick(players)?.name ?? "Server"}> ${pick(["有人看到我的镐子吗", "gg", "下界门修好了", "谁家的牛跑出来了", "今晚打末影龙？", "竹子长得真快"])}`,
  ],
  () => [
    "INFO",
    "mc_bamboo_command",
    `[${pick(players)?.name ?? "Server"}: Set the time to ${pick([1000, 6000, 13000])}]`,
  ],
  () => [
    "WARN",
    "mc_bamboo_server::tick",
    `Can't keep up! Is the server overloaded? Running ${2000 + Math.floor(Math.random() * 900)}ms or ${40 + Math.floor(Math.random() * 18)} ticks behind`,
  ],
  () => [
    "WARN",
    "mc_bamboo_server::connection",
    `${pick(players)?.name ?? "Player"} moved too quickly! ${(Math.random() * 12).toFixed(2)},${(Math.random() * 3).toFixed(2)},${(Math.random() * 12).toFixed(2)}`,
  ],
  () => [
    "DEBUG",
    "mc_bamboo_worldgen::cache",
    `terrain cache ${Math.floor(Math.random() * 200)} MiB / 256 MiB, feature cache ${Math.floor(Math.random() * 60)} MiB / 64 MiB`,
  ],
  () => [
    "DEBUG",
    "mc_bamboo_world::chunks",
    `loaded ${Math.floor(Math.random() * 40)} chunks, unloaded ${Math.floor(Math.random() * 40)}, ${800 + Math.floor(Math.random() * 300)} in memory`,
  ],
  () => ["TRACE", "mc_bamboo_protocol::codec", `keep-alive round trip ${Math.floor(Math.random() * 60)} ms`],
  () => [
    "ERROR",
    "mc_bamboo_server::connection",
    `Connection from 203.0.113.${Math.floor(Math.random() * 250)}:${40000 + Math.floor(Math.random() * 9000)} dropped: Internal Exception: io error: connection reset by peer (os error 54) while reading packet 0x1d in state Play; the client had been sending movement packets for 18 seconds before the socket closed`,
  ],
];

function chatter() {
  const levels: LogLevel[] =
    settings.logLevel === "trace"
      ? ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"]
      : settings.logLevel === "debug"
        ? ["ERROR", "WARN", "INFO", "DEBUG"]
        : ["ERROR", "WARN", "INFO"];
  const [level, target, message] = pick(CHATTER)();
  if (levels.includes(level)) {
    log(level, target, message);
  }
}

async function start(next: ServerSettings): Promise<ServerSnapshot> {
  settings = { ...next };
  problem = null;
  await new Promise((resolve) => window.setTimeout(resolve, 900));
  if (params.has("fail") || next.port === 1) {
    log("ERROR", "bamboo_desktop::controller", `failed to bind ${next.host}:${next.port}`);
    throw `端口 ${next.port} 已被占用，可能另一个 Bamboo 或 Minecraft 服务端还开着。先关掉它，或者到「设置 → 基本」换一个端口。`;
  }
  running = true;
  startedAtMs = Date.now();
  const address = snapshot().address;
  log("INFO", "mc_bamboo_server", `Starting Bamboo for Minecraft ${GAME_VERSION} (protocol ${PROTOCOL_VERSION})`);
  log("INFO", "mc_bamboo_data", "Loaded 1482 recipes, 1601 advancements, 1326 loot tables");
  log("INFO", "mc_bamboo_world", `Preparing level "${next.levelName}"`);
  log("INFO", "mc_bamboo_world", "Preparing spawn area: 100%");
  log("INFO", "mc_bamboo_server", `Bamboo is listening on ${address} for Minecraft ${GAME_VERSION}`);
  if (!next.onlineMode) {
    log("WARN", "mc_bamboo_server", "The server is running in offline mode: player names are not verified");
  }
  void emit("bamboo://state", snapshot());
  return snapshot();
}

function stop(): ServerSnapshot {
  if (running) {
    log("INFO", "mc_bamboo_server", "Stopping the server");
    log("INFO", "mc_bamboo_world::save", "Saving the world: 3 dimensions, 96 dirty chunks");
    log("INFO", "mc_bamboo_server", "Bamboo stopped");
  }
  running = false;
  startedAtMs = null;
  players = [];
  void emit("bamboo://state", snapshot());
  return snapshot();
}

function sample(timestampMs: number): MetricsSample {
  // CPU 随机游走，人越多越高；内存慢慢涨，偶尔像回收一样掉一截。
  const target = running ? 2.5 + players.length * 0.9 : 0.3;
  cpu = Math.max(0.1, cpu + (target - cpu) * 0.25 + (Math.random() - 0.5) * (running ? 2.4 : 0.3));
  if (running && Math.random() < 0.06) {
    cpu += 6 + Math.random() * 10;
  }
  const memoryTarget = running ? (620 + players.length * 46) * MIB : 96 * MIB;
  memory += (memoryTarget - memory) * 0.12 + (Math.random() - 0.3) * 6 * MIB;
  if (running && Math.random() < 0.04) {
    memory *= 0.86;
  }
  return {
    timestampMs,
    processCpu: Math.min(100, cpu),
    systemCpu: Math.min(100, cpu + 9 + Math.random() * 6),
    processMemory: Math.max(64 * MIB, memory),
    systemMemoryUsed: 20.4 * GIB + memory,
    systemMemoryTotal: 32 * GIB,
    cpuCount: CPU_COUNT,
    tick: running ? {
      phase: "running",
      targetTps: 20,
      stale: false,
      window: {
        ticks: 20,
        tps: 20,
        meanMspt: 3 + cpu * 0.2,
        peakMspt: 5 + cpu * 0.5,
        overBudget: cpu > 90 ? 1 : 0,
        islands: {
          hybrid: true,
          total: Math.max(1, Math.ceil(players.length / 4)),
          occupied: Math.ceil(players.length / 4),
          inFlight: players.length > 20 ? 1 : 0,
          behind: players.length > 20 ? 1 : 0,
          maxDebt: players.length > 20 ? 3 : 0,
        },
      },
    } : null,
    lag: running ? demoLag(params.get("lag"), timestampMs) : null,
  };
}

/** 插件开发重启：照真实后端的日志走一遍，在线玩家被踢出附提示（演示里没开转服）。 */
function devRestart(echo = true) {
  if (!running) {
    throw "服务器没有在运行";
  }
  if (echo) {
    log("INFO", "bamboo_desktop::controller", "> plugins dev-restart");
  }
  log("INFO", "mc_bamboo_game::world", "plugin dev restart: saving plugin state and restarting the server");
  for (const id of ["economy", "greeter"]) {
    log("INFO", `plugin::${id}`, `${id} disabled`);
  }
  log("INFO", "mc_bamboo_world::save", "Saving the world: 3 dimensions, 96 dirty chunks");
  for (const player of [...players]) {
    log("INFO", "mc_bamboo_server::players", `${player.name} lost connection: The server is restarting to reload its plugins.`);
  }
  players = [];
  void emit("bamboo://players", players);
  window.setTimeout(() => {
    generation += 1;
    log("INFO", "bamboo_desktop::controller", "plugin dev restart: the server restarted in this process");
    for (const id of ["greeter", "economy"]) {
      log("INFO", `plugin::${id}`, `${id} enabled`);
    }
    log("ERROR", "mc_bamboo_plugin", "plugin callback failed plugin=shops callback=on_enable panicked=true");
  }, 1200);
  return null;
}

/** 控制台命令：照真实后端先回显一行，再仿几条常用命令的输出。 */
function runCommand(line: string) {
  if (!running) {
    throw "服务器没有在运行，命令发不出去";
  }
  const text = line.trim().replace(/^\//, "");
  if (text.length === 0) {
    throw "命令是空的";
  }
  log("INFO", "bamboo_desktop::console", `> ${text}`);
  const [name, ...rest] = text.split(/\s+/);
  const argument = rest.join(" ");
  window.setTimeout(() => {
    switch (name) {
      case "list":
        log(
          "INFO",
          "mc_bamboo_command",
          `There are ${players.length} of a max of ${settings.maxPlayers} players online: ${players.map((player) => player.name).join(", ")}`,
        );
        break;
      case "whitelist":
        rosters.whitelistOn = argument === "on";
        settings.whiteList = rosters.whitelistOn;
        log("INFO", "mc_bamboo_command", `Whitelist is now turned ${argument}`);
        break;
      case "say":
        log("INFO", "mc_bamboo_server::chat", `[Server] ${argument}`);
        break;
      case "msg":
      case "tell":
      case "w":
        if (rest.length < 2) {
          log("ERROR", "mc_bamboo_command", "Usage: msg <player> <message>");
        } else if (!players.some(player => player.name === rest[0])) {
          log("ERROR", "mc_bamboo_command", "No player was found");
        }
        break;
      case "kick":
        if (players.some((player) => player.name === rest[0])) {
          log("INFO", "mc_bamboo_command", `Kicked ${rest[0]}: ${rest.slice(1).join(" ") || "Kicked by an operator"}`);
          leave(rest[0]);
        } else {
          log("ERROR", "mc_bamboo_command", "No player was found");
        }
        break;
      case "stop":
        stop();
        break;
      case "save-all":
        log("INFO", "mc_bamboo_world::save", "Saving the game (this may take a moment!)");
        log("INFO", "mc_bamboo_world::save", "Saved the game");
        break;
      case "plugins":
        if (rest[0] === "dev-restart") {
          devRestart(false);
        } else {
          log("INFO", "mc_bamboo_command", "Plugins (3): greeter, economy, shops");
        }
        break;
      case "seed":
        log("INFO", "mc_bamboo_command", "Seed: [-4172144997902289642]");
        break;
      case "help":
        log("INFO", "mc_bamboo_command", "/help [<command>]");
        log("INFO", "mc_bamboo_command", "/list [uuids]");
        log("INFO", "mc_bamboo_command", "/say <message>");
        log("INFO", "mc_bamboo_command", "/stop");
        break;
      default:
        log(
          "ERROR",
          "mc_bamboo_command",
          `Unknown or incomplete command, see below for error\n${text}<--[HERE]`,
        );
    }
  }, 60);
  return null;
}

function command(name: string, payload: unknown): unknown {
  const args = (payload ?? {}) as Record<string, unknown>;
  switch (name) {
    case "api": {
      const request = args.request as { method: string; args?: object };
      return command(request.method, request.args);
    }
    case "get_snapshot":
      return snapshot();
    case "start_server":
      return start(args.settings as ServerSettings);
    case "restart_server":
      return Promise.resolve(stop()).then(() => start(args.settings as ServerSettings));
    case "stop_server":
      return stop();
    case "rosters":
      return changeRoster(args.change as RosterChange | null);
    case "damaged_settings":
      return [...broken];
    case "reset_settings": {
      const kept = broken.map(name => `${name}.broken`);
      broken = [];
      return kept;
    }
    case "load_settings":
    case "current_settings":
      if (broken.length > 0) {
        throw "读取配置失败：/Users/steve/server/bamboo.toml 第 12 行第 14 列：字符串少了右边的引号。这一行是「forwarding = \"modern」。服务器没有启动，文件没有改动。改好再启动";
      }
      return { ...settings };
    case "save_settings": {
      const expected = args.expected as ServerSettings;
      const saved = (Object.keys(settings) as (keyof ServerSettings)[]).every(key => expected[key] === settings[key]);
      if (saved) settings = { ...(args.settings as ServerSettings) };
      return { saved, settings: { ...settings } };
    }
    case "default_settings":
      return { ...DEFAULTS };
    case "send_command":
      return runCommand(String(args.command ?? ""));
    case "recent_logs":
      return [...recentLogs];
    case "recent_metrics":
      return [...recentMetrics];
    case "list_plugins":
      return pluginsView(pluginsDir, running, generation, numberParam("plugins", -1));
    case "list_backups":
      return [...backups];
    case "verify_backup": {
      const file = backups.find(entry => entry.name === args.name);
      if (!file) throw "未找到备份文件。";
      return { files: 207, uncompressedBytes: file.size * 2 };
    }
    case "restore_backup": {
      if (running) throw "请先停止服务器，等存盘完成后再恢复。";
      const file = backups.find(entry => entry.name === args.name);
      if (!file) throw "未找到备份文件。";
      return new Promise(resolve => window.setTimeout(resolve, 900)).then(() => {
        if (params.has("fail")) throw "磁盘剩余空间不够：恢复要 1.2 GiB，现在只剩 300 MiB。现在的世界没有改动。";
        return {
          world: settings.levelName, source: file.world,
          kept: `${settings.levelName}-before-restore-20261223-040512`,
          files: 207, uncompressedBytes: file.size * 2,
        };
      });
    }
    case "create_backup": {
      if (running) throw "请先停止服务器再备份世界。";
      if (args.world !== settings.levelName) throw "世界名称已有更新，请到设置页重新读取后再备份。";
      const createdAtMs = Date.now();
      const entry = {
        name: `bamboo-${createdAtMs}-preview.zip`,
        world: settings.levelName,
        size: 132 * MIB,
        createdAtMs,
      };
      backups.unshift(entry);
      if (backups.length > 50) backups.pop();
      return entry;
    }
    case "change_plugins_dir": {
      const chosen = args.reset ? defaultPluginsDir : window.prompt("选择插件目录", pluginsDir);
      if (!chosen) return false;
      pluginsDir = chosen;
      return true;
    }
    case "dev_restart":
      return devRestart();
    case "open_plugins_dir":
      console.info(`[假后端] 打开 ${pluginsDir}`);
      return null;
    case "open_connect_help":
      console.info("[假后端] 打开「朋友连不上怎么办」");
      return null;
    case "open_server_dir":
      console.info(`[假后端] 打开 ${settings.serverDirectory}`);
      return null;
    default:
      // 窗口最小化、关闭这类命令在浏览器里没有意义，记一笔就算了。
      console.info(`[假后端] 忽略命令 ${name}`, payload);
      return null;
  }
}

export function installMock() {
  mockWindows("main");
  mockIPC(command, { shouldMockEvents: true });

  // 预览的移除逻辑读 id，实际取消订阅传 eventId。 / The mock expects id on unlisten.
  const { __TAURI_INTERNALS__: ipc } = window as typeof window & {
    __TAURI_INTERNALS__: { invoke: (name: string, args?: Record<string, unknown>) => Promise<unknown> };
  };
  const invoke = ipc.invoke;
  ipc.invoke = (name, args) =>
    invoke(name, name === "plugin:event|unlisten" ? { ...args, id: args?.eventId } : args);

  const quiet = params.has("quiet");
  const level = params.get("loglevel");
  if (level === "debug" || level === "trace") {
    settings = { ...settings, logLevel: level };
  }
  const flood = numberParam("flood", 0);

  // 开场先补满 60 秒的曲线，免得图表空着。
  const now = Date.now();
  if (params.get("state") === "running") {
    running = true;
    startedAtMs = now - 1000 * numberParam("uptime", 3725);
    const count = Math.min(500, Math.max(0, Math.floor(numberParam("players", 5))));
    settings.maxPlayers = Math.max(settings.maxPlayers, count);
    players = Array.from({ length: count }, (_, index) => {
      const name = NAMES[index] ?? `Player_${index + 1}`;
      return { name, uuid: uuidFor(name) };
    });
    log("INFO", "mc_bamboo_server", `Starting Bamboo for Minecraft ${GAME_VERSION} (protocol ${PROTOCOL_VERSION})`);
    log("INFO", "mc_bamboo_data", "Loaded 1482 recipes, 1601 advancements, 1326 loot tables");
    log("INFO", "mc_bamboo_world", 'Preparing level "world"');
    log("INFO", "mc_bamboo_server", `Bamboo is listening on 127.0.0.1:25565 for Minecraft ${GAME_VERSION}`);
    for (const player of players) {
      log("INFO", "mc_bamboo_game::chat", `System chat: ${player.name} joined the game`);
    }
    for (let index = 0; index < 30; index += 1) {
      chatter();
    }
    cpu = 6;
    memory = 700 * MIB;
  }
  for (let second = RECENT_METRICS; second > 0; second -= 1) {
    recentMetrics.push(sample(now - second * 1000));
  }
  pendingLogs = [];

  window.setInterval(() => {
    const next = sample(Date.now());
    if (running) {
      tickPlugins();
    }
    recentMetrics.push(next);
    if (recentMetrics.length > RECENT_METRICS) {
      recentMetrics.shift();
    }
    void emit("bamboo://metrics", next);
  }, 1000);

  // 和真实后端一样每 100 毫秒把攒下的日志发一批。
  window.setInterval(() => {
    if (flood > 0 && running) {
      for (let index = 0; index < flood / 10; index += 1) {
        chatter();
      }
    }
    if (pendingLogs.length > 0) {
      const batch = pendingLogs;
      pendingLogs = [];
      void emit("bamboo://log", batch);
    }
  }, 100);

  if (!quiet) {
    window.setInterval(() => {
      if (!running) {
        return;
      }
      const roll = Math.random();
      if (roll < 0.22) {
        join();
      } else if (roll < 0.34 && players.length > 2) {
        leave();
      } else if (roll < 0.8) {
        chatter();
      }
    }, 1700);
  }

  // 在浏览器控制台里手动摆场景用。
  Object.assign(window, {
    bambooMock: { join, leave, log, chatter, start: () => start(settings), stop, devRestart },
  });
}
