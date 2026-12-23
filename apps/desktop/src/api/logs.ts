import { invoke, listen } from "./transport";

export type LogLevel = "ERROR" | "WARN" | "INFO" | "DEBUG" | "TRACE";

export interface LogLine {
  id: number;
  timestampMs: number;
  level: LogLevel;
  target: string;
  message: string;
}

export const recentLogs = () => invoke<LogLine[]>("recent_logs");
export const onLogBatch = (handler: (lines: LogLine[]) => void) => listen<LogLine[]>("bamboo://log", handler);

/**
 * 执行一行控制台命令并等它的输出。权限和命令行版的终端一样（4 级），开头的 `/` 可有可无。
 * `output` 是带游戏自己翻译过的整行文字，和日志里的一样；`say` 这类说给玩家的不在里面。`ok` 是没有
 * 报错。`save-all` 等到真的存完；一分钟没做完就算没等到，结果去日志里看。
 *
 * Run one console command and wait for its output, with the terminal's permissions.
 */
export const runCommand = (line: string) => invoke<{ ok: boolean; output: string[] }>("run_command", { line });

/** 有哪几天的日志，新的在前。`bytes` 是在盘上多大，压缩过的按压缩后算。 / Newest first. */
export const logDays = () => invoke<{ day: string; bytes: number }[]>("log_days");
/**
 * 一天的日志，从最早的往后按行翻，一页最多 1000 行。`query` 只留包含它的行，不分英文大小写，`offset`
 * 也只数留下的。接着翻用 `offset + lines.length`：行特别长时一页会比 `limit` 短，看 `more`。
 * 这里的 `id` 是这天里的第几行，和实时日志的 `id` 不是一回事；没写时间的行（堆栈）跟着上一行。
 */
export const readLog = (day: string, offset: number, limit: number, query = "") =>
  invoke<{ lines: LogLine[]; more: boolean }>("read_log", { day, offset, limit, query });

export interface CrashReport {
  name: string;
  atMs: number;
  kind: "crash" | "islandDead";
  bytes: number;
}

export const crashReports = () => invoke<CrashReport[]>("crash_reports");
/** 名字只认列表里的；太长的只给前 1 MB。 */
export const readReport = (name: string) => invoke<string>("read_report", { name });
