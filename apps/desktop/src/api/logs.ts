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
 * `output` 是带游戏自己翻译过的整行文字。
 *
 * Run one console command and wait for its output, with the terminal's permissions.
 */
export const runCommand = (line: string) => invoke<{ ok: boolean; output: string[] }>("run_command", { line });

/** 有哪几天的日志，新的在前。 / Days with log files, newest first. */
export const logDays = () => invoke<{ day: string; bytes: number }[]>("log_days");
/** 一天的日志，按行翻。`query` 只留包含它的行。 */
export const readLog = (day: string, offset: number, limit: number, query = "") =>
  invoke<{ lines: LogLine[]; more: boolean }>("read_log", { day, offset, limit, query });

export interface CrashReport {
  name: string;
  atMs: number;
  kind: "crash" | "islandDead";
  bytes: number;
}

export const crashReports = () => invoke<CrashReport[]>("crash_reports");
export const readReport = (name: string) => invoke<string>("read_report", { name });
