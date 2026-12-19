import type { LogLine } from "../api/bamboo";

/** Subscribe before requesting history, but publish the initial timeline in ID order.
 * A live notification may arrive before the request resolves; it must not cause
 * the historical prefix to get dropped by the monotone append path. */
export async function bootstrapLogs(
  subscribe: (receive: (lines: LogLine[]) => void) => Promise<unknown>,
  history: () => Promise<LogLine[]>,
  append: (lines: LogLine[]) => void,
  limit: number,
) {
  let pending: LogLine[] | null = [];
  await subscribe(batch => {
    if (pending === null) append(batch);
    else pending = pending.concat(batch).slice(-limit);
  });
  let recent: LogLine[] = [];
  try {
    recent = await history();
  } finally {
    // Only sort once. Also release the buffer and enable the live path on error.
    const merged = new Map(recent.map(line => [line.id, line]));
    for (const line of pending) merged.set(line.id, line);
    pending = null;
    append([...merged.values()].sort((a, b) => a.id - b.id).slice(-limit));
  }
}
