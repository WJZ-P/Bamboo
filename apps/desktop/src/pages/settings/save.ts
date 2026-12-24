import type { ServerSettings } from "../../api";
import { settingsNotes } from "../../api";
import { go } from "../../app/route";
import { askRestart } from "../../app/power";
import { errorText, formatList, t } from "../../i18n";
import { fieldError, fieldOf, FIELDS, nameOf, type SettingField } from "../../settings/fields";
import { server } from "../../state/server";
import { type SettingKey, settings, type SettingsView } from "../../state/settings";
import { createStore } from "../../state/store";
import { toast } from "../../ui";

/**
 * 保存这一步的来回：填得不对先带去看，文件里有手写的注释先问一句，没存成的原因一直留着到下次再存。
 * 放在组件外面，切走再回来都还在。
 *
 * Saving, step by step. Kept outside the page so a failure is still there after leaving and returning.
 */
interface Saving {
  error: string | null;
  /** 存了就会没掉的注释，正等人点头。 / Comments a save would drop, waiting for a yes. */
  notes: readonly string[] | null;
}
export const saving = createStore<Saving>({ error: null, notes: null });

export const namesOf = (keys: readonly string[]) =>
  formatList(keys.map(fieldOf).filter((field) => field !== undefined).map(nameOf));

/** 填得不对的项。没改动时不去挑文件里原来的毛病。 */
export function wrongFields({ saved, draft }: SettingsView): SettingField[] {
  if (!saved || !Object.keys(draft).length) return [];
  const value: ServerSettings = { ...saved, ...draft };
  return FIELDS.filter((field) => fieldError(field, value));
}

/** 去到那一项跟前。 */
export const visit = (field: SettingField) => go("settings", field.group, field.key);

export async function save() {
  if (settings.get().saving || !Object.keys(settings.get().draft).length) return;
  const wrong = wrongFields(settings.get());
  if (wrong.length) return visit(wrong[0]);
  saving.set({ error: null, notes: null });
  const notes = await settingsNotes().catch(() => []);
  if (notes.length) saving.set({ error: null, notes });
  else await write();
}

/** 真的写进文件。 */
export async function write() {
  saving.set({ error: null, notes: null });
  try {
    const { saved, waiting } = await settings.save();
    if (!saved) {
      if (settings.get().clashes.length) go("settings", "changes");
      else saving.set({ error: t("没存上：别处也正在改。再存一次。", "Not saved: something else is changing them too. Save again."), notes: null });
      return;
    }
    if (server.get().snapshot?.state !== "running") {
      toast({ title: t("存好了", "Saved"), text: t("下次开服就用上", "In use from the next start"), icon: "gear" });
    } else if (waiting.length) {
      toast(
        { title: t("存好了", "Saved"), text: t(`${namesOf(waiting)}要重启才用上`, `${namesOf(waiting)} will need a restart`), icon: "gear" },
        { label: t("重启…", "Restart…"), run: () => void askRestart() },
      );
    } else toast({ title: t("存好了", "Saved"), text: t("已经用上了", "Already in use"), icon: "gear" });
  } catch (error) {
    saving.set({ error: errorText(error), notes: null });
  }
}

/** 全都不要了，手滑了还能要回来。 / Drops every edit, with a way back. */
export function dropAll() {
  const { draft } = settings.get();
  settings.discard();
  saving.set({ error: null, notes: null });
  toast({ title: t("改动不要了", "Edits dropped"), icon: "undo" }, {
    label: t("还是要", "Bring back"),
    run: () => Object.entries(draft).forEach(([key, value]) => settings.edit(key as SettingKey, value as never)),
  });
}
