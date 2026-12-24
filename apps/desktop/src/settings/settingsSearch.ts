import type { Text } from "../api/text";
import type { SettingField } from "./fields.ts";
import { SETTING_NAMES } from "./names.ts";

const both = ({ zh, en }: Text) => [zh, en];

/**
 * 按字找设置，几个词要都有，两种语言都认。名字里有的排在只有说明里有的前面。只看声明，不看填了什么：
 * 值（尤其是转发密钥）不能被搜出来。
 *
 * Finds settings by words of either language, all of which must match; matches in the name come first.
 * Values are never searched, so the forwarding secret cannot be found.
 */
export function settingsSearch(fields: readonly SettingField[], query: string): SettingField[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return [];
  const has = (texts: string[]) => {
    const text = texts.join("\n").toLowerCase();
    return words.every((word) => text.includes(word));
  };
  const names = (field: SettingField) => [...both(SETTING_NAMES[field.key]), field.key, field.fileKey];
  const rest = (field: SettingField) => [
    ...both(field.hint), ...("options" in field ? field.options.flatMap((option) => both(option.label)) : []),
  ];
  const named = fields.filter((field) => has(names(field)));
  return [...named, ...fields.filter((field) => !named.includes(field) && has([...names(field), ...rest(field)]))];
}
