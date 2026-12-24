import {
  type BackupInfo,
  type BackupStatus,
  backupStatus,
  getRosters,
  listBackups,
  listPlugins,
  type RosterChange,
} from "../api";
import { createQuery } from "./store";

/**
 * 打开才读的几份名单。组件里 `rosters.useAnswer()`，回 `{ value, error, loading }`；别处改过会自己再取。
 *
 * Lists read when a page opens them, and again when something changed them elsewhere.
 */

/** 管理员、白名单、封禁。服务器停着时只能看。 */
export const rosters = createQuery(() => getRosters());
/** 改一处名单，没做成会抛出原因。 */
export async function changeRoster(change: RosterChange) {
  rosters.put(await getRosters(change));
}

/** 备份：列表，加上下次什么时候、上次为什么没做成。 */
export const backups = createQuery(async (): Promise<{ list: BackupInfo[]; status: BackupStatus }> => {
  const [list, status] = await Promise.all([listBackups(), backupStatus()]);
  return { list, status };
});

/** 插件。装、停、删的回答就是新的列表，用 `plugins.put(…)` 放回来。 */
export const plugins = createQuery(listPlugins);
