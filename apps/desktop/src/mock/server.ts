import type { ServerSettings, ServerSnapshot } from "../api";
import { log } from "./logs";
import { crowd, empty } from "./players";
import { fileSettings, takeUp, waiting } from "./settings";
import { remember } from "./timeline";
import { emit, fails, HOUR, number, params, refuse, SECOND, sleep } from "./stage";

const GAME = "26.3";
let state = (params.state ?? "running") as ServerSnapshot["state"];
let problem: ServerSnapshot["problem"] = params.problem
  ? { kind: params.problem as "failed", atMs: Date.now() - 7 * HOUR }
  : null;
let startedAtMs = state === "running" ? Date.now() - number("uptime", 12_240) * SECOND : null;
let restartPlanned = false;
/** 这一次运行用的设置。 */
let used: ServerSettings | null = state === "running" ? fileSettings() : null;

export const running = () => state === "running";
export const startedAt = () => startedAtMs;

export function snapshot(): ServerSnapshot {
  const on = state === "running" && used;
  return {
    state,
    address: on ? `${on.host}:${on.port}` : null,
    lanAddress: on && on.host === "0.0.0.0" ? `192.168.1.20:${on.port}` : null,
    startedAtMs,
    maxPlayers: on ? Math.max(fileSettings().maxPlayers, crowd().length) : null,
    problem,
    waiting: on ? waiting(on) : [],
    restartPlanned,
    host: {
      kind: params.host === "panel" ? "panel" : "app",
      os: (params.os as "macos") ?? "macos",
      openFolders: params.host !== "panel",
      pickFiles: params.host !== "panel",
    },
    bambooVersion: "0.1.0-beta.2",
    gameVersion: GAME,
    protocolVersion: 777,
  };
}

export function changed() {
  emit("bamboo://state", snapshot());
  return snapshot();
}

const requireRunning = () => {
  if (!running()) throw refuse("服务器没有在运行，启动之后才能做这件事。", "The server is not running. Start it to do this.");
};
export { requireRunning };

async function start(settings: ServerSettings) {
  if (state !== "stopped") throw refuse("服务器已经在运行了", "The server is already running");
  const before = problem;
  state = "starting";
  problem = null;
  changed();
  await sleep(1400);
  if (fails("start") || settings.port === 1) {
    state = "stopped";
    problem = before;
    changed();
    log("ERROR", "bamboo_desktop::controller", `failed to bind ${settings.host}:${settings.port}`);
    throw refuse(
      `端口 ${settings.port} 已经被别的程序占了，可能另一个 Minecraft 服务端还开着。关掉它，或者换一个端口。`,
      `Port ${settings.port} is taken, perhaps by another Minecraft server. Close it or use another port.`,
    );
  }
  used = { ...settings };
  state = "running";
  startedAtMs = Date.now();
  log("INFO", "mc_bamboo_server", `Starting Bamboo for Minecraft ${GAME} (protocol 777)`);
  log("INFO", "mc_bamboo_world", `Preparing level "${settings.levelName}"`);
  log("INFO", "mc_bamboo_server", `Bamboo is listening on ${settings.host}:${settings.port}`);
  remember({ kind: "started", tookMs: 1380, by: me() });
  return changed();
}

/** 停稳要等存盘；半路说了强制就不等。 */
let forced = false;
async function stop(force: boolean) {
  if (force) {
    forced = true;
    return snapshot();
  }
  if (state !== "running") return snapshot();
  state = "stopping";
  restartPlanned = false;
  forced = false;
  const ranMs = Date.now() - (startedAtMs ?? Date.now());
  log("INFO", "mc_bamboo_server", "Stopping the server");
  changed();
  empty();
  for (let waited = 0; waited < 1600 && !forced; waited += 100) await sleep(100);
  log("INFO", "mc_bamboo_server", "Bamboo stopped");
  state = "stopped";
  startedAtMs = null;
  problem = forced || fails("save") ? { kind: "unsaved", atMs: Date.now() } : null;
  remember({ kind: "stopped", by: me(), ranMs });
  return changed();
}

async function restart(settings: ServerSettings, whenEmpty: boolean) {
  requireRunning();
  if (whenEmpty && crowd().length) {
    restartPlanned = true;
    return changed();
  }
  await stop(false);
  return start(settings);
}

/** 最后一个人走了，做之前安排好的重启。 */
export function left() {
  if (restartPlanned && !crowd().length) void restart(fileSettings(), false);
}
/** 设置存了、命令改了：哪些要等重启跟着变。 */
export function settingsChanged() {
  if (used) used = takeUp(used);
  changed();
}

export const me = () => ({ kind: "app" }) as const;

export const server = {
  get_snapshot: snapshot,
  start_server: ({ settings }: { settings: ServerSettings }) => start(settings),
  stop_server: ({ force }: { force: boolean }) => stop(force),
  restart_server: ({ settings, whenEmpty }: { settings: ServerSettings; whenEmpty: boolean }) =>
    restart(settings, whenEmpty),
  cancel_restart() {
    restartPlanned = false;
    return changed();
  },
  async dev_restart() {
    requireRunning();
    log("INFO", "mc_bamboo_game::world", "plugin dev restart: saving plugin state and restarting the server");
    await sleep(1200);
    return null;
  },
};
