import type { Text } from "./text";
import { invoke, listen } from "./transport";

/** 要做一阵的事：备份、恢复、检查、装插件都用这一种，做到哪了随时能看。 */
export interface Job {
  id: string;
  kind: "backup" | "restore" | "verify" | "plugin";
  startedAtMs: number;
  /** 0–1；还不知道多大时是空的。 */
  progress: number | null;
  step: "saving" | "packing" | "unpacking" | "checking" | "installing";
  /** 做完了：成没成，没成是为什么。 */
  done: { ok: boolean; error: Text | null } | null;
}

/** 正在做的和刚做完的。 */
export const getJobs = () => invoke<Job[]>("jobs");
export const onJob = (handler: (job: Job) => void) => listen<Job>("bamboo://job", handler);
export const cancelJob = (id: string) => invoke<void>("cancel_job", { id });

export interface BackupInfo {
  name: string;
  world: string;
  size: number;
  createdAtMs: number;
  /** 自动做的。 */
  auto: boolean;
}

/** 新的在前。 */
export const listBackups = () => invoke<BackupInfo[]>("list_backups");

export interface BackupStatus {
  /** 0 是不自动备份。 */
  everyHours: number;
  keep: number;
  /** 有人玩过才会真的做；不会自己做时是空的。 */
  nextAtMs: number | null;
  last: BackupInfo | null;
  lastError: { atMs: number; error: Text } | null;
  worldBytes: number | null;
  diskFree: number;
}

export const backupStatus = () => invoke<BackupStatus>("backup_status");

/** 现在就备份，开着服也行，游戏不停。马上返回，做到哪了看 {@link onJob}。 */
export const createBackup = (world: string) => invoke<Job>("create_backup", { world });
export const verifyBackup = (name: string) => invoke<Job>("verify_backup", { name });
export const deleteBackup = (name: string) => invoke<void>("delete_backup", { name });
/**
 * 用备份换掉现在的世界，旧世界改名留着。只能在停服时做。
 * `world` 是确认时看到的世界名字，对不上就不动。
 */
export const restoreBackup = (name: string, world: string) => invoke<Job>("restore_backup", { name, world });
/** 把一份备份交给用户：桌面端在文件夹里选中它，网页面板给一个只能用一次的下载地址。 */
export const revealBackup = (name: string) => invoke<{ url: string | null }>("reveal_backup", { name });
