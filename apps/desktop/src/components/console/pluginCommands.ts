import type { PluginsView } from "../../api";

// Match the Rust registrar's manifest::valid_id for both plugin IDs and command roots.
const isLiteral = (value: string) => /^[a-z0-9_]+$/.test(value);

/**
 * 装着的插件的命令 → 哪个插件，短名字和带插件名的都有。没在跑的、出错停了的不算。
 * Commands of the running plugins, by short and full name.
 */
export function pluginCommands({ running, plugins }: PluginsView): Map<string, string> {
  const commands = new Map<string, string>();
  if (!running) return commands;
  for (const plugin of plugins) {
    if (plugin.state !== "enabled" || !isLiteral(plugin.id)) continue;
    const name = plugin.name.trim() || plugin.id;
    for (const root of plugin.commands.filter(isLiteral)) {
      commands.set(`${plugin.id}:${root}`, name);
      if (!commands.has(root)) commands.set(root, name);
    }
  }
  return commands;
}
