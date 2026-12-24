import type { PluginsView } from "../api/bamboo";

export const PLUGIN_POLL_MS = 2000;
export const MAX_POLL_GAP_MS = 3 * PLUGIN_POLL_MS;

export interface PluginPoll {
  startedAtMs: number | null;
  receivedAt: number;
  view: PluginsView;
}

export interface ActivityDelta {
  calls: number;
  estimatedNanos: number | null;
}

export interface PluginActivity {
  seconds: number;
  callbacks: ActivityDelta;
  background: ActivityDelta;
}

function increase(previous: number, current: number) {
  if (!Number.isSafeInteger(previous) || !Number.isSafeInteger(current) || previous < 0 || current < previous) {
    return null;
  }
  return current - previous;
}

function delta(calls: number | null, nanos: number | null): ActivityDelta | null {
  if (calls === null || nanos === null) return null;
  // Entries are counted on entry, but the timer is sampled on exit. A zero difference
  // can mean no timing sample, and a late timing sample can arrive without new calls.
  return { calls, estimatedNanos: calls && nanos ? nanos : null };
}

/** Compare consecutive live polls only. IDs alone can recur after a plugin replacement. */
export function pluginActivity(previous: PluginPoll | null, current: PluginPoll) {
  const activity = new Map<string, PluginActivity>();
  if (!previous || current.startedAtMs === null || previous.startedAtMs !== current.startedAtMs ||
      !previous.view.running || !current.view.running || previous.view.directory !== current.view.directory) {
    return activity;
  }
  const elapsed = current.receivedAt - previous.receivedAt;
  if (!Number.isFinite(elapsed) || elapsed < PLUGIN_POLL_MS / 2 || elapsed > MAX_POLL_GAP_MS) return activity;
  const before = new Map(previous.view.plugins.map(plugin => [plugin.source.path, plugin]));
  for (const plugin of current.view.plugins) {
    const last = before.get(plugin.source.path);
    if (plugin.state !== "enabled" || last?.state !== "enabled" ||
        last.id !== plugin.id || last.version !== plugin.version || last.abi !== plugin.abi ||
        last.source.kind !== plugin.source.kind || last.source.target !== plugin.source.target) continue;
    const callbacks = delta(
      increase(last.callbackCalls, plugin.callbackCalls),
      increase(last.callbackNanos, plugin.callbackNanos),
    );
    const background = delta(
      increase(last.asyncCalls, plugin.asyncCalls),
      increase(last.asyncNanos, plugin.asyncNanos),
    );
    if (callbacks && background) {
      activity.set(plugin.source.path, { seconds: elapsed / 1000, callbacks, background });
    }
  }
  return activity;
}
