import type { Text, WorldChange, WorldInfo } from "../api";
import { DIMS } from "./sites";
import { RULES } from "./rules";
import { crowd, peopleAtDim } from "./players";
import { requireRunning, running, me } from "./server";
import { fileSettings, writeSetting } from "./settings";
import { log } from "./logs";
import { remember } from "./timeline";
import { emit, fails, GIB, MINUTE, number, params, quiet, refuse, sleep } from "./stage";

const rules = RULES.map((rule) => ({ ...rule }));
const DAY = 24_000;
let ticks = 127 * DAY + number("time", 6000);
let setAt = Date.now();
let weather = (params.weather ?? "clear") as WorldInfo["weather"];
let autosave = true;
let lastSavedMs = Date.now() - 6 * MINUTE;
let spawn: WorldInfo["spawn"] = { dim: DIMS[0], x: 24, y: 71, z: 40 };
let borders: WorldInfo["borders"] = DIMS.map((dim) => ({ dim, x: 0, z: 0, size: 59_999_968, targetSize: 59_999_968, leftMs: 0 }));

const ruleOn = (id: string) => rules.find((rule) => rule.id === `minecraft:${id}`)?.value === true;
const timeRunning = () => running() && !quiet && ruleOn("advance_time") && crowd().length > 0;
const now = () => ticks + (timeRunning() ? Math.floor((Date.now() - setAt) / 50) : 0);

export function worldInfo(): WorldInfo {
  const on = running();
  if (params.broken === "world" && !on) {
    throw refuse(
      "世界「world」的存档读不出来：level.dat 坏了，或者是旧版本的存档。先别开服，从备份恢复。",
      'The save of the world "world" cannot be read: level.dat is damaged, or it is from an old version. Do not start the server yet; restore a backup first.',
    );
  }
  const settings = fileSettings();
  const none = params.first && !on;
  const at = now();
  return {
    source: on ? "running" : none ? "none" : "saved",
    name: settings.levelName,
    seed: none ? settings.levelSeed : "-4172144997902289642",
    hardcore: false,
    day: none ? 0 : Math.floor(at / DAY),
    dayTime: none ? 0 : at % DAY,
    timeRunning: timeRunning(),
    weather,
    weatherLeftTicks: on ? 13_200 : null,
    difficulty: settings.difficulty,
    difficultyLocked: false,
    defaultMode: settings.gameMode,
    spawn,
    borders,
    autosave,
    lastSavedMs: none ? null : lastSavedMs,
    packs: [{ id: "vanilla", on: true }, { id: "plugin/greeter", on: true }, { id: "file/more-mobs.zip", on: false }],
    dims: on
      ? DIMS.map((id) => ({ id, players: peopleAtDim(id), chunks: 360 + peopleAtDim(id) * 210, entities: 120 + peopleAtDim(id) * 90, forced: id === DIMS[0] ? 4 : 0 }))
      : [],
    size: none ? null : { bytes: 1.2 * GIB, atMs: Date.now() - 2 * MINUTE, diskFree: 111 * GIB },
  };
}
export const pushWorld = () => {
  if (running()) emit("bamboo://world", worldInfo());
};

function noted(area: "world" | "rule", what: string, from: unknown, to: unknown) {
  remember({ kind: "changed", by: me(), area, what, from: String(from), to: String(to) });
}

async function change(edit: WorldChange) {
  requireRunning();
  await sleep(60);
  switch (edit.kind) {
    case "time": {
      const to = typeof edit.to === "number" ? edit.to : { day: 1000, noon: 6000, night: 13_000, midnight: 18_000 }[edit.to];
      const at = now();
      noted("world", "time", at % DAY, to);
      ticks = at - (at % DAY) + to;
      setAt = Date.now();
      break;
    }
    case "weather":
      noted("world", "weather", weather, edit.to);
      weather = edit.to;
      break;
    case "difficulty":
      noted("world", "difficulty", fileSettings().difficulty, edit.to);
      writeSetting("difficulty", edit.to);
      break;
    case "defaultMode":
      noted("world", "defaultMode", fileSettings().gameMode, edit.to);
      writeSetting("gameMode", edit.to);
      break;
    case "rule": {
      const rule = rules.find((each) => each.id === edit.id);
      if (!rule) throw refuse(`没有叫「${edit.id}」的游戏规则。`, `There is no game rule called "${edit.id}".`);
      if (rule.id === "minecraft:advance_time") {
        ticks = now();
        setAt = Date.now();
      }
      noted("rule", rule.id, rule.value, edit.value);
      rule.value = edit.value;
      break;
    }
    case "spawn":
      spawn = edit.at;
      break;
    case "border":
      borders = borders.map((border) =>
        border.dim === edit.dim ? { dim: edit.dim, x: edit.center[0], z: edit.center[1], size: edit.size, targetSize: edit.size, leftMs: 0 } : border);
      break;
    case "autosave":
      autosave = edit.on;
  }
  pushWorld();
  return worldInfo();
}

export const saveNow = async () => {
  await sleep(420);
  if (fails("save")) throw refuse("磁盘满了，没有存成。", "The disk is full; the world was not saved.");
  lastSavedMs = Date.now();
  log("INFO", "mc_bamboo_world::save", "Saved the game");
  pushWorld();
  return { tookMs: 214 };
};

export const world = {
  world_info: worldInfo,
  change_world: ({ change: edit }: { change: WorldChange }) => change(edit),
  game_rules: () => {
    if (params.broken === "world" && !running()) worldInfo();
    return rules.map((rule) => ({ ...rule }));
  },
  say({ text, to }: { text: string; to: string[] | null }) {
    requireRunning();
    if (fails("say")) throw refuse("没有说出去。", "It was not said.") satisfies Text;
    log("INFO", "mc_bamboo_server::chat", `[Server] ${text}`);
    const reached = to?.length ?? crowd().length;
    if (reached) remember({ kind: "said", by: me(), text });
    return { reached };
  },
  save_world() {
    requireRunning();
    return saveNow();
  },
};
