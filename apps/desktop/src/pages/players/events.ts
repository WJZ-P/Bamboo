import type { TimelineEvent } from "../../api";
import { formatSpan, t } from "../../i18n";

const who = (by: { kind: string; name?: string }) =>
  by.kind === "player" && by.name ? by.name
  : by.kind === "console" ? t("控制台", "the console") : by.kind === "auto" ? t("服务器自己", "the server") : t("管理界面", "this panel");

const REFUSED = () => ({
  whitelist: t("不在白名单里", "not on the whitelist"), banned: t("被封着", "banned"), full: t("人满了", "the server was full"),
  version: t("游戏版本不对", "wrong game version"), auth: t("正版验证没过", "could not be verified"),
  duplicate: t("同一个账号已经在里面了", "already online"), other: t("被拒绝了", "turned away"),
});
const LISTS = () => ({
  operators: [t("成了管理员", "Became an operator"), t("不再是管理员", "No longer an operator")],
  whitelist: [t("加进了白名单", "Added to the whitelist"), t("移出了白名单", "Taken off the whitelist")],
  bans: [t("被封了", "Banned"), t("放出来了", "Unbanned")],
  ipBans: [t("连 IP 一起被封了", "Address banned as well"), t("IP 放开了", "Address unbanned")],
});

/** 大事记里和这个人有关的一条，写成一句话。别的种类不在这里说。 / One line about this player, or nothing. */
export function eventText(event: TimelineEvent): string | null {
  switch (event.kind) {
    case "joined":
      return event.first ? t("第一次进来", "Joined for the first time") : t("进来了", "Joined");
    case "left": {
      const stayed = formatSpan(event.stayedMs);
      if (event.reason === "kicked") {
        return event.detail ? t(`待了 ${stayed}，被踢出去：${event.detail}`, `Kicked after ${stayed}: ${event.detail}`) : t(`待了 ${stayed}，被踢出去`, `Kicked after ${stayed}`);
      }
      const how = {
        quit: t("走了", "Left"), timeout: t("掉线了", "Lost connection"), error: t("出错断开了", "Disconnected by an error"), shutdown: t("关服时离开", "Left as the server stopped"),
      }[event.reason];
      return t(`${how}，待了 ${stayed}`, `${how} after ${stayed}`);
    }
    case "refused": {
      const why = REFUSED()[event.reason];
      return event.times ? t(`想进来 ${event.times} 次都没成：${why}`, `Tried to join ${event.times} times: ${why}`) : t(`想进来，没成：${why}`, `Could not join: ${why}`);
    }
    case "roster":
      return t(`${LISTS()[event.list][event.add ? 0 : 1]}，${who(event.by)}改的`, `${LISTS()[event.list][event.add ? 0 : 1]} by ${who(event.by)}`);
    case "said":
      return t(`说：${event.text}`, `Said: ${event.text}`);
    case "crashed":
      return t("服务器出事时在线", "Was online when the server went down");
    case "islandDead":
      return t("他那一片出错停下了", "The area they were in broke down");
    default:
      return null;
  }
}
