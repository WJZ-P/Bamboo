import type { PlayerView, ServerSnapshot } from "../api/bamboo";

export type PlayerAction = {
  kind: "message" | "kick";
  player: PlayerView;
  startedAtMs: number | null;
};

export const MAX_PLAYER_TEXT = 256;

/** 能进服的名字：1–16 个可见 ASCII 字符，和服务端登录时的检查一样（`is_valid_player_name`）。 */
export const isPlayerName = (name: string) => /^[!-~]{1,16}$/.test(name);

/**
 * 命令里的玩家名。不带引号的只能用这些字符，其余的（`#`、`@`、引号……）整个加引号、转义，
 * 名字就只是一个参数：空格进不来，`@a` 在引号里也只是名字，不是选择器。
 */
const nameArgument = (name: string) =>
  /^[A-Za-z0-9_.+-]+$/.test(name) ? name : `"${name.replace(/["\\]/g, "\\$&")}"`;

export function playerTargetError(action: PlayerAction, snapshot: ServerSnapshot | null) {
  const { name, uuid } = action.player;
  if (!isPlayerName(name) || !uuid) {
    return "这个玩家的名字或身份信息无效，请检查在线名单。";
  }
  if (!snapshot?.running || snapshot.startedAtMs === null || action.startedAtMs !== snapshot.startedAtMs) {
    return "服务器已停止或重新启动，请关闭后重新选择玩家。";
  }
  // select.rs resolves literal names case-insensitively. Don't rely on the first match.
  const matches = snapshot.players.filter(player => player.name.toLowerCase() === name.toLowerCase());
  if (matches.length > 1) return "有多名玩家使用相同的名字，请先解决重名问题。";
  if (matches[0]?.name !== name || matches[0].uuid !== uuid) {
    return "玩家已离开或身份已改变，请关闭后重新选择。";
  }
  return null;
}

export function playerTextError(kind: PlayerAction["kind"], input: string) {
  // MessageArgument parses selectors inside both messages and kick reasons.
  if (/[@＠]/u.test(input)) return "请去掉 @ 或目标选择器。";
  if (/[\p{Cc}\p{Zl}\p{Zp}\p{Cs}]/u.test(input)) return "只能输入单行文字，不要使用换行或控制字符。";
  if (Array.from(input).length > MAX_PLAYER_TEXT) return `最多输入 ${MAX_PLAYER_TEXT} 个字符。`;
  if (kind === "message" && !input.trim()) return "请输入消息内容。";
  return null;
}

/** The recipient is fixed at dialog open. Only these two verbs accept an editable final text argument. */
export function playerCommand(action: PlayerAction, snapshot: ServerSnapshot, input: string) {
  const error = playerTargetError(action, snapshot) ?? playerTextError(action.kind, input);
  if (error) return { error };
  const text = input.trim();
  const name = nameArgument(action.player.name);
  if (action.kind === "message") return { command: `msg ${name} ${text}` };
  if (action.kind === "kick") return { command: text ? `kick ${name} ${text}` : `kick ${name}` };
  return { error: "未知玩家操作。" };
}
