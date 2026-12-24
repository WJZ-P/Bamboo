import { cancelJob, getJobs, type Job, onJob } from "../api";
import { createStore } from "./store";

/**
 * 要做一阵的事：备份、恢复、核对、装插件。哪个窗口开的头都看得到。
 *
 *     const running = jobs.use(runningJob);
 *
 * Backups, restores, checks and plugin installs, whichever window started them.
 */
export const jobs = createStore<readonly Job[]>([]);

export const runningJob = (all: readonly Job[]) => all.find((job) => !job.done);

const watchers = new Set<(job: Job) => void>();
/** 一件事做完了，成没成看 `job.done`。 */
export function onJobDone(handler: (job: Job) => void) {
  watchers.add(handler);
  return () => {
    watchers.delete(handler);
  };
}

function accept(job: Job) {
  const all = jobs.get();
  const old = all.find(({ id }) => id === job.id);
  // 请求的回答可能比推来的「做完了」还晚到。 / The answer may arrive after the push that ended it.
  if (old?.done && !job.done) return;
  jobs.set(old ? all.map((each) => (each === old ? job : each)) : [...all, job]);
  if (job.done && !old?.done) watchers.forEach((watcher) => watcher(job));
}

/** 开始一件事：`await begin(createBackup(world))`。没开成会抛出原因。 */
export async function begin(started: Promise<Job>) {
  const job = await started;
  accept(job);
  return job;
}

const cancelled = new Set<string>();
/** 自己取消的，不算没做成。 / Cancelled here, so its end is no failure. */
export const wasCancelled = (job: Job) => cancelled.has(job.id);
export async function cancel(job: Job) {
  cancelled.add(job.id);
  try {
    await cancelJob(job.id);
  } catch (error) {
    cancelled.delete(job.id);
    throw error;
  }
}

let listening: Promise<unknown> | null = null;
let first = true;
export async function readJobs() {
  await (listening ??= onJob(accept));
  const all = await getJobs();
  // 打开界面以前就做完的，不再当成刚做完。 / What ended before this page opened is not news.
  if (first) jobs.set([...all, ...jobs.get().filter(({ id }) => !all.some((job) => job.id === id))]);
  else all.forEach(accept);
  first = false;
}
