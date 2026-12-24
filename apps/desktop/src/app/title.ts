import { t } from "../i18n";
import { lag } from "../state/performance";
import { players } from "../state/players";
import { phaseOf, server } from "../state/server";
import { settings } from "../state/settings";
import { serverName } from "./serverName";
import { phaseName } from "./status";

/**
 * 标签页标题跟着服务器走：「9 人在玩 – 竹林小镇」。开着一排标签页时不点开也知道好不好。
 *
 * The tab's title says how the server is, so a row of tabs can be read without opening any.
 */
export function startTitle() {
  const write = () => {
    const phase = phaseOf(server.get());
    const count = players.get().list.length;
    const state = !phase ? ""
      : phase !== "running" ? phaseName(phase)
      : lag.get()?.now ? t(`卡了 · ${count} 人`, `Slow · ${count} on`)
      : t(`运行中 · ${count} 人`, `Running · ${count} on`);
    const title = [state, serverName(settings.get().saved?.motd)].filter(Boolean).join(" – ");
    if (document.title !== title) document.title = title;
  };
  const watched = [server, players, lag, settings].map((store) => store.subscribe(write));
  write();
  return () => watched.forEach((stop) => stop());
}
