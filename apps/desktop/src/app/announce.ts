import type { Job, TimelineEvent } from "../api";
import { errorText, formatBytes, formatMs, formatPeople, formatSpan, t } from "../i18n";
import { onJobDone, wasCancelled } from "../state/jobs";
import { plugins } from "../state/lists";
import { server } from "../state/server";
import { onEvent } from "../state/timeline";
import { toast } from "../ui";
import { hrefTo } from "./route";

const look = (label: string, href: string) => ({ label, run: () => void (location.hash = href) });
const pluginName = (id: string) => plugins.get().value?.plugins.find((plugin) => plugin.id === id)?.name ?? id;

/**
 * 出了什么事弹一条，哪个窗口、哪条命令做的都一样。只说值得抬头看一眼的：来来去去的人、改了哪个设置
 * 都在大事记里，不在这里吵。
 *
 * Says what just happened, whoever did it. Only what is worth looking up for; comings, goings and
 * changed settings stay in the timeline.
 */
function tell(event: TimelineEvent) {
  switch (event.kind) {
    case "started":
      return toast({ title: t("开好了！", "It is up!"), text: t(`用了 ${formatMs(event.tookMs)}`, `Took ${formatMs(event.tookMs)}`), icon: "grass" });
    case "stopped":
      // 重启中间那一停不用说。 / Not halfway through a restart.
      if (server.get().restarting) return;
      return toast({ title: t("停好了", "Stopped"), text: t(`世界存好了，这次开了 ${formatSpan(event.ranMs)}`, `The world is saved. It ran for ${formatSpan(event.ranMs)}`), icon: "sign" });
    case "crashed":
      return toast.bad({
        title: t("服务器出错停了", "The server crashed"),
        text: event.online.length ? t(`${formatPeople(event.online)} 被断开了`, `${formatPeople(event.online)} got disconnected`) : undefined,
      }, look(t("看日志", "See the log"), hrefTo("console")));
    case "joined":
      return event.first && toast({ title: t("来了新人", "Someone new"), text: t(`${event.name} 第一次来`, `${event.name} joined for the first time`), icon: "head" }, look(t("看看他", "Look"), hrefTo("players", event.uuid)));
    case "backup":
      return event.ok
        ? toast({ title: t("备份好了！", "Backed up!"), text: formatBytes(event.bytes), icon: "chest" })
        : toast.bad({ title: event.auto ? t("自动备份没做成", "The automatic backup failed") : t("没备份成", "The backup failed"), text: event.error ? t(event.error) : undefined });
    case "restored":
      return toast({ title: t("恢复好了！", "Restored!"), text: event.keptAs ? t(`原来的世界留成了 ${event.keptAs}`, `The old world is kept as ${event.keptAs}`) : undefined, icon: "chest" });
    case "islandDead":
      return toast.bad({
        title: t("有一片停住了", "One area stopped"),
        text: t(`${event.x}, ${event.z} 附近出错停了${event.players.length ? `，${formatPeople(event.players)} 在那里` : ""}`,
          `Around ${event.x}, ${event.z} an error stopped it${event.players.length ? `, with ${formatPeople(event.players)} there` : ""}`),
      }, look(t("去看看", "Look"), hrefTo("perf")));
    case "plugin": {
      const name = pluginName(event.plugin);
      if (event.what === "failed") {
        return toast.bad({ title: t(`插件 ${name} 出错了`, `Plugin ${name} failed`), text: event.detail ?? undefined }, look(t("去看看", "Look"), hrefTo("plugins", event.plugin)));
      }
      if (event.what === "installed") return toast({ title: t("插件装好了！", "Plugin installed!"), text: name, icon: "plugin" });
      if (event.what === "updated") return toast({ title: t("插件更新好了！", "Plugin updated!"), text: `${name} ${event.detail ?? ""}`.trim(), icon: "plugin" });
    }
  }
}

/** 没做成的都从这里说；做成了的，大事记里有的上面说过了，只剩核对。 */
function finish(job: Job) {
  const { ok, error } = job.done!;
  if (wasCancelled(job)) return toast({ title: t("取消了", "Cancelled"), icon: "sign" });
  if (ok) return job.kind === "verify" && toast({ title: t("这份备份是好的", "This backup is fine"), icon: "chest" });
  // 备份没做成，大事记也会来一条，不说两遍。 / The timeline reports failed backups as well.
  if (job.kind === "backup") return;
  const title = {
    restore: t("没恢复成", "The restore failed"),
    verify: t("这份备份是坏的", "This backup is damaged"),
    plugin: t("插件没装上", "The plugin was not installed"),
  }[job.kind];
  toast.bad({ title, text: error ? errorText({ text: error }) : undefined });
}

export function startAnnouncing() {
  onEvent((event, again) => {
    if (!again) tell(event);
  });
  onJobDone(finish);
}
