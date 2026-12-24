import type { ServerSettings } from "../api/bamboo";

type Key = keyof ServerSettings;

/** Flat settings are compared per field against the last snapshot seen by this editor.
 * Never put values in the conflict report: a changed field can be a forwarding secret. */
export function compareSettings(base: ServerSettings, mine: ServerSettings, current: ServerSettings) {
  const changed = (Object.keys(current) as Key[]).filter(k => !Object.is(current[k], base[k]));
  const conflicts = changed.filter(k => !Object.is(mine[k], base[k]) && !Object.is(mine[k], current[k]));
  return { changed, conflicts };
}

/** Only replace fields chosen from the server. Text still being edited in the
 * other fields (including incomplete numeric input) remains in the draft. */
export function incomingPatch(base: ServerSettings, mine: ServerSettings, current: ServerSettings, take: Set<Key>) {
  const { changed, conflicts } = compareSettings(base, mine, current);
  return Object.fromEntries(changed.filter(k => !conflicts.includes(k) || take.has(k)).map(k => [k, current[k]]));
}
