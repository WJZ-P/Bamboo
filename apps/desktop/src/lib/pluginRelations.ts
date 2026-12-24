import type { PluginView } from "../api";

type Requirement = PluginView["dependencies"][number];

export type PluginRelation = Requirement & {
  target: PluginView | null;
  /** 找不到对应的那一个：没装、同一个 id 有几份、清单坏了、写了自己。 */
  issue: "missing" | "duplicate" | "broken" | "self" | null;
};

/** Resolve against the entire scan, not the search results. The host alone evaluates version ranges. */
export function pluginRelations(plugins: PluginView[], current: PluginView) {
  const byId = new Map<string, PluginView | null>();
  for (const plugin of plugins) {
    const duplicate = byId.has(plugin.id) || plugin.reason === "duplicateId";
    byId.set(plugin.id, duplicate ? null : plugin);
  }

  function resolve(dependency: Requirement): PluginRelation {
    const found = byId.get(dependency.id);
    const issue = found === undefined ? "missing"
      : found === null ? "duplicate"
      : found.reason === "manifest" ? "broken"
      : found.source.path === current.source.path ? "self"
      : null;
    return { ...dependency, target: issue ? null : found ?? null, issue };
  }

  const direct = current.dependencies.map(resolve);
  const dependents: PluginRelation[] = [];
  // A malformed manifest may carry a fallback file name instead of an ID. Do not
  // attribute requirements to a specific file when multiple packages share its ID.
  const ambiguous = !byId.get(current.id) || current.reason === "manifest";
  if (!ambiguous) {
    for (const plugin of plugins) {
      if (plugin.source.path === current.source.path) continue;
      for (const dependency of plugin.dependencies) {
        if (dependency.id === current.id) dependents.push(resolve({ ...dependency, id: plugin.id }));
      }
    }
  }
  return {
    required: direct.filter(row => !row.optional),
    optional: direct.filter(row => row.optional),
    dependents,
    ambiguous,
  };
}
