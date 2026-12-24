import { emit as emitNative } from "@tauri-apps/api/event";

import type { Text } from "../api";
import { type Params, readParams } from "./scenes";

/** 假后端各题目共用的：参数、随机数、名字，怎么推事件、怎么说没做成。 */
export const params: Params = readParams(window.location.search);
export const number = (name: keyof Params, fallback: number) => {
  const value = Number(params[name]);
  return params[name] && Number.isFinite(value) ? value : fallback;
};
export const quiet = Boolean(params.quiet);
export const fails = (what: string) => ["all", "1", what].some((word) => params.fail?.split(",").includes(word));

export const MIB = 1024 ** 2;
export const GIB = 1024 ** 3;
export const SECOND = 1000;
export const MINUTE = 60 * SECOND;
export const HOUR = 60 * MINUTE;
export const DAY_MS = 24 * HOUR;

export const sleep = (ms: number) => new Promise<void>((resolve) => window.setTimeout(resolve, ms));
/** 没做成。后端给的就是这样两种语言各一句。 */
export const refuse = (zh: string, en: string): Text => ({ zh, en });

export const emit = (event: string, payload: unknown) => void emitNative(event, payload);

/** 固定种子的随机数，同一个种子每次一样。 */
export function seeded(seed: number) {
  let state = seed >>> 0;
  return () => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state / 2 ** 32;
  };
}
export const pick = <T>(items: readonly T[], random = Math.random) => items[Math.floor(random() * items.length)];

export function uuidOf(name: string) {
  let state = 2166136261;
  for (const char of name) state = Math.imul(state ^ char.charCodeAt(0), 16777619);
  state >>>= 0;
  // 和 `seeded` 差在这里不截成整数再乘：改了的话，每个人的脸就都变了。 / Changing this changes every face.
  const random = () => {
    state = (state * 1664525 + 1013904223) >>> 0;
    return state / 2 ** 32;
  };
  const hex = (count: number) =>
    Array.from({ length: count }, () => Math.floor(random() * 16).toString(16)).join("");
  return `${hex(8)}-${hex(4)}-4${hex(3)}-a${hex(3)}-${hex(12)}`;
}

export const NAMES = [
  "Zhuzi", "PandaRoll", "Lapis_Lin", "OakLog42", "Miner_Wu", "EnderTea", "RedstoneLi", "Bao_Zi", "SkyBridge",
  "Mooncake", "TorchBug", "FernGully", "Cobble_Q", "NightOwl_7", "DeepslateDan", "MossyMeng", "Kelp_Forest",
  "AmethystYu", "GlowSquid9", "HoneyBlock", "IronGolem_X", "Sapling", "QuartzQi", "Wheat_Farm",
];
export const nameAt = (index: number) => NAMES[index] ?? `Player_${index + 1}`;
