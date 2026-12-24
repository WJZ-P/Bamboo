const MIB = 1024 ** 2;
const GIB = 1024 ** 3;

export function formatPercent(value: number) {
  return `${value < 10 ? value.toFixed(1) : Math.round(value)}%`;
}

export function formatBytes(bytes: number) {
  // 刚建的世界和它的备份不到 1 MB，不写成 0 MB。 / A new world is less than one MB, not zero.
  if (bytes > 0 && bytes < MIB) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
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

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const hourMinute = new Intl.DateTimeFormat("zh-CN", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
const monthDay = new Intl.DateTimeFormat("zh-CN", { month: "long", day: "numeric" });
const yearDay = new Intl.DateTimeFormat("zh-CN", { year: "numeric", month: "long", day: "numeric" });
const whole = new Intl.NumberFormat("zh-CN", { maximumFractionDigits: 0 });

/** 当地的第几天，用来数隔了几天。 */
function dayNumber(at: number) {
  const date = new Date(at);
  return Math.floor(Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / DAY);
}

/** 今天的只写几点，别的日子前面带上哪天：21:27、昨天 21:27、12月20日 21:27。 */
export function formatWhen(at: number, now = Date.now()) {
  const days = dayNumber(now) - dayNumber(at);
  const clock = hourMinute.format(at);
  if (days === 0) return clock;
  if (days === 1) return `昨天 ${clock}`;
  if (days === -1) return `明天 ${clock}`;
  const sameYear = new Date(at).getFullYear() === new Date(now).getFullYear();
  return `${(sameYear ? monthDay : yearDay).format(at)} ${clock}`;
}

/** 「2026-12-23」这样的一天：今天、昨天、12月20日。 */
export function formatDay(day: string, now = Date.now()) {
  const noon = new Date(`${day}T12:00:00`).getTime();
  const days = dayNumber(now) - dayNumber(noon);
  if (days === 0) return "今天";
  if (days === 1) return "昨天";
  return (new Date(noon).getFullYear() === new Date(now).getFullYear() ? monthDay : yearDay).format(noon);
}

/** 有多久：40 秒、26 分钟、3 小时 24 分、2 天 3 小时。只写最大的两级，超过十小时不写分。 */
export function formatSpan(ms: number) {
  if (ms < MINUTE - 500) return `${Math.max(0, Math.round(ms / 1000))} 秒`;
  const minutes = Math.max(1, Math.round(ms / MINUTE));
  if (minutes < 60) return `${minutes} 分钟`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return minutes % 60 && hours < 10 ? `${hours} 小时 ${minutes % 60} 分` : `${hours} 小时`;
  return hours % 24 ? `${Math.floor(hours / 24)} 天 ${hours % 24} 小时` : `${Math.floor(hours / 24)} 天`;
}

export const formatAgo = (at: number, now = Date.now()) => (now - at < MINUTE ? "刚刚" : `${formatSpan(now - at)}前`);

/** 1,849 这样分好组的整数。 */
export const formatNumber = (value: number) => whole.format(value);

/** 两个以内全写，再多写「Steve 等 5 人」。名单只给了前几个时，`total` 是一共几个。 */
export function formatPeople(names: readonly string[], total = names.length) {
  if (total <= 2 && names.length === total) return names.join("、");
  return names.length ? `${names[0]} 等 ${total} 人` : `${total} 个人`;
}

/** 维度给人看的名字。数据包加的写它自己的名字。 */
export const dimensionName = (id: string) =>
  ({ "minecraft:overworld": "主世界", "minecraft:the_nether": "下界", "minecraft:the_end": "末地" })[id]
  ?? id.replace(/^minecraft:/, "");

/** 游戏里的几点：0 刻是早上六点，1000 刻一小时。 */
export function worldTime(ticks: number) {
  const minutes = Math.floor((((ticks + 6000) % 24_000) * 60) / 1000);
  return `${twoDigits(Math.floor(minutes / 60))}:${twoDigits(minutes % 60)}`;
}

export const placeText = (x: number, y: number | null, z: number) =>
  [x, y, z].filter((part) => part !== null).map((part) => Math.floor(part)).join(" ");

export const MODE_NAMES = { survival: "生存", creative: "创造", adventure: "冒险", spectator: "旁观" } as const;
export const WEATHER_NAMES = { clear: "晴", rain: "下雨", thunder: "打雷" } as const;
export const DIFFICULTY_NAMES = { peaceful: "和平", easy: "简单", normal: "普通", hard: "困难" } as const;

/** 文件多大，小文件也说得清：312 B、41 KB、3.4 MB。 */
export const formatSize = (bytes: number) =>
  bytes < 1024 ? `${bytes} B` : bytes < MIB ? `${Math.round(bytes / 1024)} KB` : bytes < GIB ? `${(bytes / MIB).toFixed(1)} MB` : formatBytes(bytes);
