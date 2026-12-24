import type { GameModeName, IslandsFrame, Place } from "../../api";
import { formatNumber, L, t } from "../../i18n";
import type { Living } from "../../state/frames";
import type { Choice } from "../../ui";

/** 这一页到处要说的话：在哪、什么模式、为什么没做成。 / Words used all over the page. */

const DIMENSIONS: Record<string, { zh: string; en: string }> = {
  "minecraft:overworld": L("主世界", "Overworld"),
  "minecraft:the_nether": L("下界", "Nether"),
  "minecraft:the_end": L("末地", "The End"),
};
export const dimensionName = (id: string) => (DIMENSIONS[id] ? t(DIMENSIONS[id]) : id.replace(/^minecraft:/, ""));
export const dimensions = () => Object.keys(DIMENSIONS).map((value) => ({ value, label: dimensionName(value) }));

const WAYS = [
  L("东", "E"), L("东南", "SE"), L("南", "S"), L("西南", "SW"), L("西", "W"), L("西北", "NW"), L("北", "N"), L("东北", "NE"),
];
/** 离出生点这么近就说「出生点附近」。 */
const NEAR = 96;

/** 在哪，说给人听的：出生点附近、西南 960 格、地下 -51、下界。 */
export function whereabouts({ dim, x, y, z }: Pick<Living, "dim" | "x" | "y" | "z">, spawn: Place | undefined) {
  if (dim !== "minecraft:overworld") return dimensionName(dim);
  if (y !== null && y < 0) return t(`地下 ${Math.floor(y)}`, `Underground ${Math.floor(y)}`);
  if (!spawn || spawn.dim !== dim) return dimensionName(dim);
  const [dx, dz] = [x - spawn.x, z - spawn.z];
  const far = Math.hypot(dx, dz);
  if (far < NEAR) return t("出生点附近", "Near spawn");
  const way = t(WAYS[Math.round(Math.atan2(dz, dx) / (Math.PI / 4) + 8) % 8]);
  const blocks = formatNumber(Math.round(far / 10) * 10);
  return t(`${way} ${blocks} 格`, `${blocks} blocks ${way}`);
}

/** 坐标，和 F3 里一样取整。 */
export const coordinates = ({ x, y, z }: { x: number; y: number | null; z: number }) =>
  y === null ? `${Math.floor(x)} ? ${Math.floor(z)}` : `${Math.floor(x)} ${Math.floor(y)} ${Math.floor(z)}`;
export const placeText = (place: Place) => `${dimensionName(place.dim)} ${coordinates(place)}`;

const MODES = {
  creative: L("创造模式", "Creative"),
  survival: L("生存模式", "Survival"),
  adventure: L("冒险模式", "Adventure"),
  spectator: L("旁观模式", "Spectator"),
};
export const modeName = (mode: GameModeName) => t(MODES[mode]);
const MODE_ICONS = { creative: "grass", survival: "sword", adventure: "map", spectator: "enderEye" } as const;
/** 顺序和游戏里 F3+F4 的一样。 */
export const modeChoices = (now: GameModeName | null, name?: string): Choice<GameModeName>[] =>
  (Object.keys(MODES) as GameModeName[]).map((value) => ({
    value,
    label: modeName(value),
    icon: MODE_ICONS[value],
    note: value === now ? t("现在就是", "Current mode") : name ? t(`把 ${name} 换过去`, `Switch ${name} to it`) : t("都换过去", "Switch all of them"),
  }));

/** 管理员的四级各能做什么。 */
export const levelText = (level: number) =>
  t(
    ["没有权限", "能在出生点保护区里盖东西", "还能用改世界、换模式、传送这些命令", "还能踢人、封人、给别人权限", "什么都能做，包括关服"][level] ?? "",
    ["No permissions", "Can build inside spawn protection", "Also world, mode and teleport commands", "Also kicking, banning and ranks", "Everything, even stopping the server"][level] ?? "",
  );

export const islandState = (state: IslandsFrame["islands"][number]["state"]) =>
  ({ ok: null, slow: t("那边卡", "Laggy"), stuck: t("那边没反应", "Not responding") })[state];

/** 这么久以前的位置就算旧的了；跟不上的岛本来就会差一秒左右。 */
export const OLD_MS = 2500;
