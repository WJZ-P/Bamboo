const MIB = 1024 ** 2;
const GIB = 1024 ** 3;

export function formatPercent(value: number) {
  return `${value < 10 ? value.toFixed(1) : Math.round(value)}%`;
}

export function formatBytes(bytes: number) {
  return bytes >= GIB ? `${(bytes / GIB).toFixed(1)} GB` : `${Math.round(bytes / MIB)} MB`;
}

/** 和任务管理器一样写成 `20.4/30.9 GB（66%）`。 */
export function formatSystemMemory(used: number, total: number) {
  const percent = Math.round((used / total) * 100);
  return `${(used / GIB).toFixed(1)}/${(total / GIB).toFixed(1)} GB（${percent}%）`;
}

/** 内存曲线的上限：从 64 MB 起翻倍，直到比最近 60 秒的最大值高出一截，曲线不会顶到边。 */
export function memoryScale(values: number[]) {
  const peak = Math.max(0, ...values) * 1.1;
  let scale = 64 * MIB;
  while (scale < peak) {
    scale *= 2;
  }
  return scale;
}

const twoDigits = (value: number) => String(value).padStart(2, "0");

/** 运行时长写成 `01:02:07`；超过一天时小时数接着往上加。 */
export function formatDuration(totalSeconds: number) {
  const seconds = Math.max(0, Math.floor(totalSeconds));
  const hours = Math.floor(seconds / 3600);
  const minutes = Math.floor((seconds % 3600) / 60);
  return `${twoDigits(hours)}:${twoDigits(minutes)}:${twoDigits(seconds % 60)}`;
}

const timeFormat = new Intl.DateTimeFormat("zh-CN", {
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hour12: false,
});

export const formatClock = (timestampMs: number) => timeFormat.format(timestampMs);

/** 把文字写进剪贴板，成功与否都告诉调用方。 */
export async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** 通配监听地址对应本机的环回入口。 / Resolve wildcard listeners for a local connection. */
export function localAddress(address: string) {
  return address.replace(/^0\.0\.0\.0:/, "127.0.0.1:").replace(/^\[::\]:/, "[::1]:");
}
