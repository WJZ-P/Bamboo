import type { DifficultyName, GameModeName, Weather } from "../../api";
import { errorText, t } from "../../i18n";
import { toast } from "../../ui";

/** 维度给人看的名字。数据包加的写它自己的名字。 */
export const dimName = (dim: string) =>
  ({
    "minecraft:overworld": t("主世界", "Overworld"),
    "minecraft:the_nether": t("下界", "Nether"),
    "minecraft:the_end": t("末地", "End"),
  })[dim] ?? dim.replace(/^minecraft:/, "");

export const weatherName = (weather: Weather) =>
  ({ clear: t("晴", "Clear"), rain: t("下雨", "Rain"), thunder: t("打雷", "Thunder") })[weather];

export const difficultyName = (difficulty: DifficultyName) =>
  ({ peaceful: t("和平", "Peaceful"), easy: t("简单", "Easy"), normal: t("普通", "Normal"), hard: t("困难", "Hard") })[difficulty];

export const modeName = (mode: GameModeName) =>
  ({ survival: t("生存", "Survival"), creative: t("创造", "Creative"), adventure: t("冒险", "Adventure"), spectator: t("旁观", "Spectator") })[mode];

/** 游戏里的几点：6 点天亮，1000 刻一小时。 */
export function worldTime(dayTime: number) {
  const minutes = Math.floor((dayTime * 60) / 1000 + 360) % 1440;
  return `${String(Math.floor(minutes / 60)).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;
}

export const placeText = (x: number, y: number | null, z: number) =>
  [x, y, z].filter((part) => part !== null).map((part) => Math.floor(part)).join(" ");

/** 做一件事，没做成就弹一条说为什么。回答做没做成。 / Runs something and says why when it fails. */
export async function told(work: Promise<unknown>, title: string) {
  try {
    await work;
    return true;
  } catch (error) {
    toast.bad({ title, text: errorText(error) });
    return false;
  }
}
