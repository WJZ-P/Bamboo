import type { ServerSettings } from "../api/bamboo";
import type { SettingField } from "./fields";

/**
 * Compare with the last saved snapshot, not factory defaults. Search field metadata only:
 * values (including the forwarding secret) must not be discoverable through search.
 */
export function settingsSearch(
  fields: readonly SettingField[],
  saved: ServerSettings,
  draft: ServerSettings,
  query: string,
  changesOnly: boolean,
  editingKey: keyof ServerSettings | null,
) {
  const dirtyKeys = new Set<keyof ServerSettings>();
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const results = fields.filter(field => {
    const dirty = draft[field.key] !== saved[field.key];
    if (dirty) dirtyKeys.add(field.key);
    // Typing "200" passes through "20". Keep the row until the editor loses focus.
    if (changesOnly && !dirty && field.key !== editingKey) return false;
    if (!words.length) return true;
    const choices = "options" in field ? field.options.map(option => option.label) : [];
    const text = [field.label, field.hint, field.fileKey, field.key, ...choices].join("\n").toLowerCase();
    return words.every(word => text.includes(word));
  });
  return { dirtyKeys, results };
}
