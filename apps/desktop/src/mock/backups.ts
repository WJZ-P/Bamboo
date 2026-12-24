import type { BackupInfo, BackupStatus, Job, Text } from "../api";
import { log } from "./logs";
import { me, running } from "./server";
import { fileSettings } from "./settings";
import { remember } from "./timeline";
import { worldInfo } from "./world";
import { DAY_MS, emit, fails, GIB, HOUR, MIB, params, refuse, sleep } from "./stage";

const now = Date.now();
let list: BackupInfo[] = params.first
  ? []
  : [
      { name: "bamboo-1766540000000-77c2.zip", world: "world", size: 1.21 * GIB, createdAtMs: now - 0.9 * HOUR, auto: true },
      { name: "bamboo-1766500000000-91ab.zip", world: "world", size: 1.19 * GIB, createdAtMs: now - 9 * HOUR, auto: true },
      { name: "bamboo-1766480000000-c0de.zip", world: "world", size: 1.19 * GIB, createdAtMs: now - 14 * HOUR, auto: false },
      { name: "bamboo-1766400000000-5e1f.zip", world: "world", size: 1.1 * GIB, createdAtMs: now - 1.4 * DAY_MS, auto: true },
      { name: "bamboo-1766000000000-0f3c.zip", world: "old-survival", size: 87 * MIB, createdAtMs: now - 6 * DAY_MS, auto: false },
    ];
let lastError: BackupStatus["lastError"] = fails("backup")
  ? { atMs: now - 15 * HOUR, error: { zh: "磁盘满了", en: "The disk is full" } }
  : null;

const jobs: Job[] = [];
const cancelled = new Set<string>();
const CANCELLED: Text = { zh: "已经取消", en: "Cancelled" };

/** 一步一步做，进度照真的那样推。 / Runs through the steps, pushing progress like the real one. */
export function work(kind: Job["kind"], steps: [Job["step"], ms: number][], finish: () => Text | null): Job {
  const busy = jobs.find((job) => !job.done);
  if (busy) throw refuse("正在备份或恢复世界，做完再来。", "A backup or restore is running. Try again when it is done.");
  const id = `job-${Date.now().toString(36)}`;
  const update = (part: Partial<Job>) => {
    const index = jobs.findIndex((job) => job.id === id);
    jobs[index] = { ...jobs[index], ...part };
    emit("bamboo://job", jobs[index]);
  };
  jobs.push({ id, kind, startedAtMs: Date.now(), progress: null, step: steps[0][0], done: null });
  const first = jobs.at(-1)!;
  void (async () => {
    for (const [step, ms] of steps) {
      const measured = step !== "saving";
      update({ step, progress: measured ? 0 : null });
      for (let spent = 0; spent < ms; spent += 150) {
        await sleep(150);
        if (cancelled.has(id)) {
          update({ done: { ok: false, error: CANCELLED } });
          return;
        }
        if (measured) update({ progress: Math.min(1, (spent + 150) / ms) });
      }
    }
    const error = finish();
    update({ done: { ok: !error, error } });
  })();
  return first;
}

const find = (name: string) => {
  const found = list.find((backup) => backup.name === name);
  if (!found) throw refuse("未找到这份备份。", "That backup was not found.");
  return found;
};

function create(auto: boolean) {
  const { levelName } = fileSettings();
  return work("backup", [["saving", 700], ["packing", 5200]], () => {
    const error = fails("backup") ? { zh: "磁盘满了", en: "The disk is full" } : null;
    const createdAtMs = Date.now();
    const entry = { name: `bamboo-${createdAtMs}-d3f0.zip`, world: levelName, size: 1.22 * GIB, createdAtMs, auto };
    if (error) lastError = { atMs: createdAtMs, error };
    else {
      list = [entry, ...list];
      lastError = null;
    }
    log(error ? "ERROR" : "INFO", "mc_bamboo_server::backup", error ? "backup failed: disk full" : `backed up to ${entry.name}`);
    remember({ kind: "backup", ok: !error, auto, name: error ? null : entry.name, bytes: error ? 0 : entry.size, error });
    return error;
  });
}
/** `job=backup`：开场就正在备份，停在半路不动。 */
export function startScene() {
  if (params.job !== "backup") return;
  jobs.push({ id: "job-scene", kind: "backup", startedAtMs: now - 5200, progress: 0.42, step: "packing", done: null });
}

export const backups = {
  jobs: () => jobs.slice(-20),
  cancel_job({ id }: { id: string }) {
    cancelled.add(id);
    const scene = jobs.findIndex((job) => job.id === id && id === "job-scene");
    if (scene >= 0) {
      jobs[scene] = { ...jobs[scene], done: { ok: false, error: CANCELLED } };
      emit("bamboo://job", jobs[scene]);
    }
    return null;
  },
  list_backups: () => [...list],
  backup_status: (): BackupStatus => {
    const { backupIntervalHours: everyHours, backupKeep: keep } = fileSettings();
    return {
      everyHours,
      keep,
      nextAtMs: running() && everyHours ? now + (everyHours - 0.9) * HOUR : null,
      last: list[0] ?? null,
      lastError,
      worldBytes: params.first ? null : 1.2 * GIB,
      diskFree: 111 * GIB,
    };
  },
  create_backup({ world }: { world: string }) {
    if (world !== fileSettings().levelName) throw refuse("世界名字已经改了，重新看一眼再备份。", "The world was renamed. Look again before backing up.");
    return create(false);
  },
  verify_backup({ name }: { name: string }) {
    find(name);
    return work("verify", [["checking", 2400]], () => null);
  },
  delete_backup({ name }: { name: string }) {
    find(name);
    list = list.filter((backup) => backup.name !== name);
    return null;
  },
  restore_backup({ name }: { name: string; world: string }) {
    if (running()) throw refuse("请先停止服务器，等存盘完成后再恢复。", "Stop the server and wait for it to save before restoring.");
    const { name: chosen } = find(name);
    return work("restore", [["checking", 900], ["unpacking", 3600]], () => {
      if (fails("restore")) {
        return { zh: "磁盘剩余空间不够：恢复要 1.2 GB，现在只剩 300 MB。现在的世界没有改动。", en: "Not enough disk space: restoring needs 1.2 GB and 300 MB are left. The world was not touched." };
      }
      delete params.broken;
      delete params.first;
      remember({ kind: "restored", name: chosen, keptAs: "world-before-restore-20261224-101512", by: me() });
      worldInfo();
      return null;
    });
  },
  reveal_backup({ name }: { name: string }) {
    find(name);
    return { url: params.host === "panel" ? "data:application/zip;base64,UEsFBgAAAAAAAAAAAAAAAAAAAAAAAA==" : null };
  },
};
