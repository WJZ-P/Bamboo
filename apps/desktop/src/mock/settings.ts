import type { ServerSettings, SettingsResult } from "../api";
import { me, settingsChanged } from "./server";
import { remember } from "./timeline";
import { fails, params, refuse } from "./stage";

type Key = keyof ServerSettings;

export const DEFAULTS: ServerSettings = {
  serverDirectory: "/Users/steve/Library/Application Support/com.wjz.bamboo/server",
  host: "0.0.0.0",
  port: 25565,
  publicAddress: "",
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
  maxPrePlayConnections: 1024,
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
  mobThrottleDistance: 64,
  mobSleepDistance: 128,
  chunkWorkerThreads: 0,
  spawnPerPlayerCap: true,
  backupIntervalHours: 6,
  backupKeep: 10,
  logLevel: "info",
};

const level = params.loglevel;
let file: ServerSettings = params.first
  ? { ...DEFAULTS }
  : {
      ...DEFAULTS,
      motd: "竹林小镇",
      difficulty: "normal",
      maxPlayers: Math.max(20, Math.ceil(Number(params.players ?? 0) / 100) * 100),
      logLevel: level === "debug" || level === "trace" ? level : "info",
    };
let damaged = params.broken === "settings" ? ["server.properties", "bamboo.toml"] : [];

/** 手写的注释，存一次就没了。 */
let notes = params.notes ? ["# 周末开 40 个人，平常 20", "# 种子别外传"] : [];

export const fileSettings = () => ({ ...file });

/** 开着服改了马上生效的，和后端 `live_changes` 一样。 */
const LIVE: readonly Key[] = [
  "maxPlayers", "motd", "viewDistance", "simulationDistance", "gameMode", "forceGameMode", "difficulty",
  "whiteList", "spawnProtection", "allowFlight", "playerIdleTimeout", "publicAddress",
];
const differing = (a: ServerSettings, b: ServerSettings) => (Object.keys(a) as Key[]).filter((key) => a[key] !== b[key]);

export const takeUp = (used: ServerSettings): ServerSettings => ({
  ...used,
  ...Object.fromEntries(LIVE.map((key) => [key, file[key]])),
});
export const waiting = (used: ServerSettings) => differing(used, file).filter((key) => !LIVE.includes(key));

/** 命令、世界页改到文件里的。 */
export function writeSetting<K extends Key>(key: K, value: ServerSettings[K]) {
  file = { ...file, [key]: value };
  settingsChanged();
}

function read() {
  if (damaged.length) {
    throw refuse(
      "bamboo.toml 第 12 行第 14 列写坏了：字符串少了右边的引号。文件没有动过，改好就能开服。",
      "Line 12, column 14 of bamboo.toml is broken: a string misses its closing quote. The file was left alone.",
    );
  }
  return fileSettings();
}

export const settings = {
  load_settings: read,
  current_settings: read,
  default_settings: () => ({ ...DEFAULTS }),
  damaged_settings: () => [...damaged],
  settings_notes: () => [...notes],
  reset_settings() {
    const kept = damaged.map((name) => `${name}.broken`);
    damaged = [];
    return kept;
  },
  save_settings({ settings: next, expected }: { settings: ServerSettings; expected: ServerSettings }): SettingsResult {
    const before = file;
    if (differing(expected, before).some((key) => next[key] !== before[key])) {
      return { saved: false, settings: fileSettings(), applied: [], waiting: [] };
    }
    if (fails("settings")) throw refuse("保存设置失败：磁盘满了", "Cannot save the settings: the disk is full");
    notes = [];
    file = { ...next };
    const keys = differing(before, file);
    for (const key of keys) {
      const secret = key === "forwardingSecret";
      const [from, to] = secret ? ["", ""] : [String(before[key]), String(file[key])];
      remember({ kind: "changed", by: me(), area: "settings", what: key, from, to });
    }
    settingsChanged();
    return {
      saved: true,
      settings: fileSettings(),
      applied: keys.filter((key) => LIVE.includes(key)),
      waiting: keys.filter((key) => !LIVE.includes(key)),
    };
  },
};
