import { createStore } from "./store";

/** 插件配置里没存的改动，关掉窗口、换到别的页也还在。键是「插件/文件」。 / Unsaved edits of plugin config files. */
export interface PluginDraftText {
  text: string;
  /** 从盘上读到时的样子，存的时候拿 `hash` 对。 */
  read: string;
  hash: string;
}

export const pluginDrafts = createStore<Readonly<Record<string, PluginDraftText>>>({});

export function keepDraft(key: string, draft: PluginDraftText | null) {
  const { [key]: _, ...rest } = pluginDrafts.get();
  pluginDrafts.set(draft ? { ...rest, [key]: draft } : rest);
}

/** 这个插件有没有没存的配置。 */
export const hasDraft = (id: string) => (all: Readonly<Record<string, PluginDraftText>>) =>
  Object.keys(all).some((key) => key.startsWith(`${id}/`));
