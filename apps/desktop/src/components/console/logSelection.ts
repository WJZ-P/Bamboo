import type { LogLevel, LogLine } from "../../api";
import { t } from "../../i18n/language.ts";

function firstAfter(lines: LogLine[], id: number) {
  let low = 0;
  let high = lines.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (lines[middle].id > id) high = middle;
    else low = middle + 1;
  }
  return low;
}

/** The store publishes new arrays in ascending ID order. A pause keeps one bounded snapshot
 * even when the live buffer rolls over. Only new matching entries contribute to the badge. */
export function logReader(
  read: () => LogLine[],
  levels: LogLevel[] | null,
  query: string,
  paused: LogLine[] | null,
) {
  const filtered = levels !== null || query !== "";
  const matches = (line: LogLine) =>
    (!levels || levels.includes(line.level)) && (!query || line.message.toLowerCase().includes(query));

  let previous: LogLine[] | undefined;
  let lastTrace = -1;
  let lastDebug = -1;
  let snapshot = { lines: [] as LogLine[], visible: [] as LogLine[], trace: false, debug: false, unread: 0 };

  return () => {
    const live = read();
    if (live === previous) return snapshot;
    const lines = paused ?? live;
    if (!previous || !paused) {
      const oldest = lines[0]?.id ?? Infinity;
      const start = firstAfter(lines, previous?.at(-1)?.id ?? -1);
      if (lines.length === 0) lastTrace = lastDebug = -1;
      const added: LogLine[] = [];
      for (let i = start; i < lines.length; i++) {
        const line = lines[i];
        if (line.level === "TRACE") lastTrace = line.id;
        if (line.level === "DEBUG") lastDebug = line.id;
        if (filtered && matches(line)) added.push(line);
      }
      let visible = lines;
      if (filtered) {
        // Reuse the previous filtered array when an entire batch misses the filter.
        visible = snapshot.visible;
        const dropped = firstAfter(visible, oldest - 1);
        if (dropped) visible = visible.slice(dropped);
        if (added.length) visible = visible.concat(added);
      }
      snapshot = { lines, visible, trace: lastTrace >= oldest, debug: lastDebug >= oldest, unread: 0 };
    }
    if (paused) {
      const start = firstAfter(live, previous?.at(-1)?.id ?? paused.at(-1)?.id ?? -1);
      let unread = snapshot.unread;
      if (!filtered) {
        unread += live.length - start;
      } else {
        for (let i = start; i < live.length; i++) if (matches(live[i])) unread++;
      }
      if (snapshot.unread !== unread) snapshot = { ...snapshot, unread };
    }
    previous = live;
    return snapshot;
  };
}

// Mask the whole logical entry. A value can be quoted, contain spaces or span several lines.
const sensitive = /(?:password|passwd|secret|token|api[-_ ]?key|authorization|bearer\s|cookie|令牌|密钥|密码)/i;
export function protectLog(message: string, containsPrivateValue: (text: string) => boolean) {
  return sensitive.test(message) || containsPrivateValue(message) ? t("[敏感内容已隐藏]", "[hidden]") : message;
}

/** Format on explicit copy/download only. Include only the timestamp, level and sanitized message. */
export function logText(lines: LogLine[], containsPrivateValue: (text: string) => boolean) {
  return lines.map(line => {
    const body = protectLog(line.message, containsPrivateValue).replace(/\r\n?|\n/g, "\n    ");
    return `[${new Date(line.timestampMs).toISOString()}] [${line.level}] ${body}`;
  }).join("\n");
}
