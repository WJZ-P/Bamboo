import { language, n, t } from "./language.ts";

/** 时间、长短、大小、数字的写法，跟着现在的语言走。 / How times, spans, sizes and numbers read. */

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

const locale = () => (language() === "zh" ? "zh-CN" : "en-US");

/** 建一个 Intl 对象要几十微秒，表格里每格都要用，按语言留着。 / Intl objects are slow to build. */
function kept<T>(make: (locale: string) => T): () => T {
  const made = new Map<string, T>();
  return () => {
    const key = locale();
    let value = made.get(key);
    if (!value) made.set(key, (value = make(key)));
    return value;
  };
}

const clock = kept((l) => new Intl.DateTimeFormat(l, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" }));
const seconds = kept(
  (l) => new Intl.DateTimeFormat(l, { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" }),
);
const monthDay = kept((l) => new Intl.DateTimeFormat(l, { month: l === "en-US" ? "short" : "long", day: "numeric" }));
const yearDay = kept(
  (l) => new Intl.DateTimeFormat(l, { year: "numeric", month: l === "en-US" ? "short" : "long", day: "numeric" }),
);
const whole = kept((l) => new Intl.NumberFormat(l, { maximumFractionDigits: 0 }));
const tenth = kept((l) => new Intl.NumberFormat(l, { minimumFractionDigits: 1, maximumFractionDigits: 1 }));

/** 几点几分：21:27。 */
export const formatClock = (at: number) => clock().format(at);
/** 几点几分几秒：21:27:08。日志用。 */
export const formatSeconds = (at: number) => seconds().format(at);

/** 当地的第几天，用来数隔了几天；夏令时那天只有 23 小时也不会数错。 */
function dayNumber(at: number) {
  const date = new Date(at);
  return Math.floor(Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / DAY);
}

/** 今天、昨天、明天，再远写日期，不是今年的带上年份。 */
export function formatDay(at: number, now = Date.now()) {
  const days = dayNumber(now) - dayNumber(at);
  if (days === 0) return t("今天", "Today");
  if (days === 1) return t("昨天", "Yesterday");
  if (days === -1) return t("明天", "Tomorrow");
  return (new Date(at).getFullYear() === new Date(now).getFullYear() ? monthDay() : yearDay()).format(at);
}

/** 今天的只写几点，别的日子前面带上哪天：21:27、昨天 21:27、12月20日 21:27。 */
export function formatWhen(at: number, now = Date.now()) {
  return dayNumber(now) === dayNumber(at) ? formatClock(at) : `${formatDay(at, now)} ${formatClock(at)}`;
}

/** 写全的时刻，放在悬停提示里。 */
export const formatDate = (at: number) => `${yearDay().format(at)} ${formatSeconds(at)}`;

/**
 * 有多久：40 秒、26 分钟、3 小时 24 分、2 天 3 小时。只写最大的两级，超过十小时不写分。
 *
 * A length of time in at most two units.
 */
export function formatSpan(ms: number) {
  if (ms < MINUTE) {
    const s = Math.max(0, Math.round(ms / SECOND));
    if (s < 60) return t(`${s} 秒`, `${s} s`);
  }
  const m = Math.max(1, Math.round(ms / MINUTE));
  if (m < 60) return t(`${m} 分钟`, `${m} min`);
  const h = Math.floor(m / 60);
  const rest = m % 60;
  if (h < 24) return rest && h < 10 ? t(`${h} 小时 ${rest} 分`, `${h} h ${rest} min`) : t(`${h} 小时`, `${h} h`);
  const d = Math.floor(h / 24);
  return h % 24 ? t(`${d} 天 ${h % 24} 小时`, `${n(d, "day")} ${h % 24} h`) : t(`${d} 天`, n(d, "day"));
}

/** 离现在多久：刚刚、3 分钟前。 */
export function formatAgo(at: number, now = Date.now()) {
  const past = now - at;
  return past < MINUTE ? t("刚刚", "just now") : t(`${formatSpan(past)}前`, `${formatSpan(past)} ago`);
}

/** 1,849 这样分好组的整数。 */
export const formatNumber = (value: number) => whole().format(value);
/** 保留一位小数：11.6。 */
export const formatTenth = (value: number) => tenth().format(value);
export const formatPercent = (part: number) => `${Math.round(part * 100)}%`;
/** 一刻、延迟这类毫秒数：11.6 毫秒。超过 100 不写小数。 */
export const formatMs = (value: number, whole = value >= 100) =>
  t(`${whole ? formatNumber(value) : formatTenth(value)} 毫秒`, `${whole ? formatNumber(value) : formatTenth(value)} ms`);

const UNITS = ["KB", "MB", "GB", "TB"];

/** 文件、内存有多大：318 KB、12 MB、1.2 GB。不是空的至少写 1 KB。 */
export function formatBytes(bytes: number) {
  let value = bytes / 1024;
  let unit = 0;
  for (; Math.round(value) >= 1024 && unit < UNITS.length - 1; unit += 1) value /= 1024;
  return `${unit >= 2 ? formatTenth(value) : formatNumber(unit ? value : Math.ceil(value))} ${UNITS[unit]}`;
}

/** 几样东西连起来：甲、乙、丙 / A, B, and C。 */
export function formatList(names: readonly string[]) {
  if (language() === "zh") return names.join("、"); // verbatim
  return new Intl.ListFormat("en").format(names);
}

/** 几个人：两个以内全写，再多写「Steve 等 5 人」。名单只给了前几个时，`total` 是一共几个。 */
export function formatPeople(names: readonly string[], total = names.length) {
  if (total <= 2 && names.length === total) return formatList(names);
  return names.length === 0
    ? t(`${total} 个人`, n(total, "player"))
    : t(`${names[0]} 等 ${total} 人`, `${names[0]} and ${n(total - 1, "other")}`);
}
