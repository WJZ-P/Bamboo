import type { PluginsView } from "../../api";
import { t } from "../../i18n/language.ts";

export interface CommandSuggestion {
  text: string;
  hint: string;
  // Present only for plugin entries. Match the short root, insert the unambiguous full name.
  root?: string;
}

// Match the Rust registrar's manifest::valid_id for both plugin IDs and command roots.
const isLiteral = (value: string) => typeof value === "string" && /^[a-z0-9_]+$/.test(value);

export function pluginSuggestions(view: PluginsView): CommandSuggestion[] {
  if (!view.running) return [];
  const options = new Map<string, CommandSuggestion>();
  for (const plugin of view.plugins) {
    if (plugin.state !== "enabled" || !isLiteral(plugin.id)) continue;
    for (const root of plugin.commands) {
      if (!isLiteral(root)) continue;
      // Vanilla names and earlier plugins can take the short name. The snapshot lists
      // registered commands, not the winners of the server's short-name resolution.
      const text = `${plugin.id}:${root} `;
      options.set(text, { text, root, hint: t(`插件 · ${plugin.name.trim() || plugin.id}`, `Plugin · ${plugin.name.trim() || plugin.id}`) });
    }
  }
  return [...options.values()];
}

export function matchingCommands(
  input: string,
  builtins: readonly CommandSuggestion[],
  plugins: readonly CommandSuggestion[],
): CommandSuggestion[] {
  const typed = input.replace(/^\//, "").toLowerCase();
  if (!typed) return [];
  const hits = builtins.filter(item => item.text.startsWith(typed) && item.text !== typed);
  for (const plugin of plugins) {
    if (plugin.text !== typed && (plugin.text.startsWith(typed) || plugin.root?.startsWith(typed))) hits.push(plugin);
    if (hits.length >= 24) break; // More specific prefixes, including the namespace, narrow a long list.
  }
  return hits;
}
