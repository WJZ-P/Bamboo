import { formatNumber, t } from "../i18n";

/** 样张里的假人假数据，固定的，每次截图都一样。 / Fixed sample data. */
let seed = 7;
const random = () => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed / 2 ** 32;
};
const hex = (length: number) => Array.from({ length }, () => Math.floor(random() * 16).toString(16)).join("");

const NAMES = ["Steve", "Alex", "Panda_233", "Mochi", "Kelp", "iron_pick", "rainy_day", "OldWang", "a_very_long_name"];

export interface Person {
  id: string;
  name: string;
  place: () => string;
  slow: boolean;
  mode: "survival" | "creative";
  ping: number;
  hp: number;
  minutes: number;
}

const WAYS = [
  () => t("东边", "East"), () => t("东南", "Southeast"), () => t("南边", "South"), () => t("西南", "Southwest"),
  () => t("西边", "West"), () => t("西北", "Northwest"), () => t("北边", "North"), () => t("东北", "Northeast"),
];

export const PEOPLE: readonly Person[] = Array.from({ length: 500 }, (_, index) => {
  const far = Math.round(random() * 1200) * 10;
  const way = WAYS[Math.floor(random() * WAYS.length)];
  return {
    id: `${hex(8)}-${hex(4)}-4${hex(3)}-a${hex(3)}-${hex(12)}`,
    name: NAMES[index] ?? `player_${index}`,
    place: () =>
      far < 1600 ? t("出生点附近", "Near spawn") : t(`${way()} ${formatNumber(far)} 格`, `${way()}, ${formatNumber(far)} blocks`),
    slow: index === 2 || index === 5,
    mode: random() < 0.1 ? "creative" : "survival",
    ping: Math.round(12 + random() ** 4 * 500),
    hp: [20, 17, 9, 20, 4, 14][index % 6],
    minutes: Math.round(1 + random() ** 2 * 600),
  };
});

export const NOW = new Date(2026, 11, 23, 21, 36).getTime();
const HOUR = 3_600_000;
export const DAY_POINTS = 480;
export const DAY_STEP = (24 * HOUR) / DAY_POINTS;
export const DAY_FROM = NOW - 24 * HOUR;

/** 一天里人多人少、偶尔卡一下、有一段没开服。 */
export const HISTORY = Array.from({ length: DAY_POINTS }, (_, index) => {
  const at = DAY_FROM + index * DAY_STEP;
  const hour = new Date(at).getHours() + new Date(at).getMinutes() / 60;
  if (hour >= 4.2 && hour < 8.6) return null;
  const busy = hour < 2 ? 0.7 - hour * 0.3 : hour < 9 ? 0.05 : hour < 18 ? 0.28 + Math.sin(hour) * 0.1 : 0.5 + (hour - 18) * 0.12;
  const spike = index > 426 && index < 436 ? 44 : index > 468 && index < 472 ? 31 : 0;
  const ms = 1.2 + busy * 10 + random() * 1.6 + spike;
  return { ms, peak: ms * 1.6 + random() * 9, players: Math.round(busy * 10), memory: 0.72 + busy * 0.6 + random() * 0.02 };
});
