import { type BackupInfo, type BackupStatus, backupStatus, listBackups } from "../api";
import { createQuery } from "./store";

/** 备份：列表，加上下次什么时候、上次为什么没做成。打开才读，做完一份自己再读。 */
export const backups = createQuery(async (): Promise<{ list: BackupInfo[]; status: BackupStatus }> => {
  const [list, status] = await Promise.all([listBackups(), backupStatus()]);
  return { list, status };
});
