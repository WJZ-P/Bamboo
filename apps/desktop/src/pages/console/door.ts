import type { LogLine, TimelineEvent } from "../../api";
import { formatSpan, language, n, t } from "../../i18n";
import { timelineOf } from "../../state/timeline";

/** 谁来过、谁走了、谁没进来。从大事记里来，跨重启都在，也不靠认日志里的字。 / From the timeline, not log text. */
export const doors = timelineOf("joined", "left", "refused");

function sentence(event: TimelineEvent): string {
  if (event.kind === "joined") {
    return event.first ? t(`${event.name} 来了，第一次来`, `${event.name} joined for the first time`) : t(`${event.name} 来了`, `${event.name} joined`);
  }
  if (event.kind === "left") {
    const { name } = event;
    const stayed = t(`，待了 ${formatSpan(event.stayedMs)}`, ` after ${formatSpan(event.stayedMs)}`);
    const why = event.detail ? t(`：${event.detail}`, `: ${event.detail}`) : "";
    return {
      quit: t(`${name} 走了`, `${name} left`) + stayed,
      kicked: t(`${name} 被请出去了`, `${name} was kicked`) + stayed + why,
      timeout: t(`${name} 断网了`, `${name} lost the connection`) + stayed,
      error: t(`${name} 连接出错，断开了`, `${name} was disconnected by an error`) + stayed + why,
      shutdown: t(`${name} 因为停服离开`, `${name} left when the server stopped`) + stayed,
    }[event.reason];
  }
  if (event.kind !== "refused") return "";
  const { detail, times } = event;
  const name = event.name ?? t("有人", "Someone");
  const why = {
    whitelist: t("不在白名单里", "not on the whitelist"),
    banned: detail ? t(`被封禁了：${detail}`, `banned: ${detail}`) : t("被封禁了", "banned"),
    full: t("人满了", "the server is full"),
    version: t("游戏版本不对", "wrong game version"),
    auth: detail === "authservers_down" ? t("连不上微软的验证服务器", "Microsoft's sign-in servers did not answer") : t("没有通过正版验证", "the account could not be verified"),
    duplicate: t("同一个账号已经在里面", "the account is already playing"),
    other: detail ?? t("读条时自己断开了", "disconnected while loading"),
  }[event.reason];
  return t(`${name} 没进来：${why}`, `${name} could not join: ${why}`) + (times && times > 1 ? t(`（试了 ${times} 次）`, ` (${n(times, "attempt")})`) : "");
}

const made = new WeakMap<TimelineEvent, LogLine & { spoken: string }>();
/** 写成和日志一样的一行，好放在同一个框里。 */
export function doorLine(event: TimelineEvent): LogLine {
  let line = made.get(event);
  if (line?.spoken !== language()) {
    line = { spoken: language(), id: event.id, timestampMs: event.atMs, level: "INFO", target: event.kind, message: sentence(event) };
    made.set(event, line);
  }
  return line;
}
