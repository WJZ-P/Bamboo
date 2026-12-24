import {
  currentSettings,
  damagedSettings,
  defaultSettings,
  loadSettings,
  resetSettings,
  saveSettings,
  type ServerSettings,
  type SettingsResult,
} from "../api";
import { createStore } from "./store";

/**
 * 设置：文件里存着的、出厂的，和还没保存的改动。改动放在这里，切页、换语言、收起窗口都不会丢。
 *
 *     const port = settings.useValue("port");       // 改了的给改了的，没改的给存着的
 *     settings.edit("port", 25566);
 *     await settings.save();
 *
 * The files, the factory settings and the edits not saved yet. Edits live here, so changing the
 * page or the language keeps them.
 */
export type SettingKey = keyof ServerSettings;
export type Draft = Partial<ServerSettings>;

export interface SettingsView {
  saved: ServerSettings | null;
  defaults: ServerSettings | null;
  /** 改过、还没存的项。改回原样就不在里面了。 */
  draft: Draft;
  /**
   * 改过、同时别处也改成了别的值的项（保存时才发现）。留着自己的就再存一次，要别处的就 `discard` 它。
   * Edited here and changed to something else elsewhere, found out on saving.
   */
  clashes: readonly SettingKey[];
  saving: boolean;
  /** 读不了设置的原因。`damaged` 是写坏了的那几个文件，能用 `repair` 重新生成。 */
  error: unknown;
  damaged: readonly string[];
}

const store = createStore<SettingsView>({
  saved: null, defaults: null, draft: {}, clashes: [], saving: false, error: null, damaged: [],
});
const change = (part: Partial<SettingsView>) => store.set({ ...store.get(), ...part });

const keysOf = (draft: Draft) => Object.keys(draft) as SettingKey[];
const without = (draft: Draft, gone: (key: SettingKey) => boolean): Draft =>
  Object.fromEntries(Object.entries(draft).filter(([key]) => !gone(key as SettingKey)));

/** 文件里的换了：和改动一样的不用再存，别的改动留着。 */
function adopt(saved: ServerSettings) {
  const { draft } = store.get();
  change({ saved, draft: without(draft, (key) => draft[key] === saved[key]), error: null, damaged: [] });
}

async function read(from: () => Promise<ServerSettings>) {
  try {
    adopt(await from());
  } catch (error) {
    change({ error });
    change({ damaged: await damagedSettings().catch(() => []) });
    throw error;
  }
}

export const settings = {
  ...store,

  /** 打开界面、点「重新读取」时用。读不成时原因在 `error` 里。 */
  async load() {
    change({ error: null });
    await Promise.all([
      read(loadSettings).catch(() => {}),
      store.get().defaults ?? defaultSettings().then((defaults) => change({ defaults }), () => {}),
    ]);
  },
  /** 命令改过设置，再看一眼文件，不写任何东西。 / A command may have changed the files. */
  look: () => read(currentSettings).catch(() => {}),
  /** 存着的那份，没读到就先读；读不成抛出原因。开服要用它。 */
  async saved() {
    if (!store.get().saved) await read(loadSettings);
    return store.get().saved!;
  },

  useValue: <K extends SettingKey>(key: K): ServerSettings[K] | undefined =>
    store.use(({ draft, saved }) => (key in draft ? (draft[key] as ServerSettings[K]) : saved?.[key])),
  /** 有几项没保存。 */
  useUnsaved: () => store.use(({ draft }) => keysOf(draft).length),

  edit<K extends SettingKey>(key: K, value: ServerSettings[K]) {
    const { saved, draft, clashes } = store.get();
    const same = saved?.[key] === value;
    change({
      draft: same ? without(draft, (each) => each === key) : { ...draft, [key]: value },
      clashes: clashes.filter((each) => each !== key),
    });
  },
  /** 不要了：给 `key` 就只退那一项。 */
  discard(key?: SettingKey) {
    const { draft, clashes } = store.get();
    change({
      draft: key ? without(draft, (each) => each === key) : {},
      clashes: key ? clashes.filter((each) => each !== key) : [],
    });
  },
  /**
   * 存改动。`saved` 是 false 时没存：别处改过同样的项，见 `clashes`；再存一次就是用自己的。
   * 别处改了别的项不碍事，直接一起存下。
   *
   * Saves the edits. With `saved: false` nothing was written because the same settings changed
   * elsewhere, listed in `clashes`; saving again keeps these ones. Other changes do not get in the way.
   */
  async save(): Promise<SettingsResult> {
    change({ saving: true });
    try {
      for (let tries = 0; ; tries += 1) {
        const base = await settings.saved();
        const { draft } = store.get();
        const result = await saveSettings({ ...base, ...draft }, base);
        const clashes = result.saved
          ? []
          : keysOf(draft).filter((key) => base[key] !== result.settings[key] && draft[key] !== result.settings[key]);
        adopt(result.settings);
        change({ clashes });
        if (result.saved || clashes.length || tries) return result;
      }
    } finally {
      change({ saving: false });
    }
  },
  /** 写坏的文件改名留底，写出默认的。返回留底的名字。 */
  async repair() {
    const kept = await resetSettings();
    await settings.load();
    return kept;
  },
};
