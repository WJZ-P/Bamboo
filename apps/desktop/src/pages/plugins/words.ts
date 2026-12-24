import type { PluginView } from "../../api";
import type { IconName } from "../../ui";
import { errorText, formatTenth, t } from "../../i18n";
import { toast } from "../../ui";

/** 插件叫什么：清单里的名字，坏包没有名字就用文件名。 */
export const nameOf = (plugin: Pick<PluginView, "name" | "id" | "file">) => plugin.name || plugin.id || plugin.file;

const FACES: readonly IconName[] = ["gem", "shield", "scroll", "sign", "bolt", "bamboo", "chest", "map", "crown", "sapling", "bucket", "apple", "pickaxe", "bread", "enderEye"];

/** 插件自己没有图标，按 id 挑一个，同一个插件永远是同一个。 / Plugins bring no icon; the id picks one for good. */
export function faceOf(id: string): IconName {
  let sum = 7;
  for (let i = 0; i < id.length; i += 1) sum = (sum * 31 + id.charCodeAt(i)) >>> 0;
  return FACES[sum % FACES.length];
}

/**
 * 在用的放右边，没在用的放左边。改过还没重启的，按重启以后算。
 *
 * Which column a plugin belongs to; a change waiting for a restart already counts.
 */
export function inUse({ state, pending, facts }: PluginView) {
  if (pending === "off" || pending === "remove") return false;
  if (pending === "on" || pending === "install") return facts === null;
  return state !== "skipped";
}

/** 没装上、不是自己关掉的，或者跑着跑着停了的。 */
export const inTrouble = ({ state, reason }: PluginView) => state === "disabled" || (state === "skipped" && reason !== "turnedOff");

/** 重启以后会怎样。 */
export function pendingText({ pending, pendingVersion }: PluginView) {
  if (pending === "install") return t("重启后装上", "Loads after a restart");
  if (pending === "update") return pendingVersion ? t(`重启后换成 ${pendingVersion}`, `${pendingVersion} after a restart`) : t("重启后换新", "Replaced after a restart");
  if (pending === "remove") return t("重启后删掉", "Gone after a restart");
  if (pending === "on") return t("重启后启用", "On after a restart");
  if (pending === "off") return t("重启后停用", "Off after a restart");
  return null;
}

/** 一刻里占多少。大多数插件不到 0.1 毫秒。 */
export const costText = (ms: number) =>
  ms < 0.05 ? t("每刻占不到 0.1 毫秒", "Under 0.1 ms a tick") : t(`每刻占 ${formatTenth(ms)} 毫秒`, `${formatTenth(ms)} ms a tick`);
/** 一刻一共 50 毫秒，一个插件占到这么多就该看看了。 */
export const HEAVY_MS = 5;

/** 做一件事，没做成弹一条说为什么。 */
export async function told(work: Promise<unknown>, title: string) {
  try {
    await work;
    return true;
  } catch (error) {
    toast.bad({ title, text: errorText(error) });
    return false;
  }
}
