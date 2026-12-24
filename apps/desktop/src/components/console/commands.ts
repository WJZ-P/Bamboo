import type { Text } from "../../api/text";
import { L } from "../../i18n/language.ts";

/** 常用命令，控制台补全和全局搜索都用。末尾有空格的是后面还要填。 / A trailing space means more to fill in. */
export const COMMANDS: readonly { text: string; hint: Text }[] = [
  { text: "help", hint: L("列出能用的命令", "List the commands") },
  { text: "list", hint: L("看现在谁在线", "Who is online") },
  { text: "say ", hint: L("以服务器的名义说一句话", "Speak as the server") },
  { text: "save-all", hint: L("马上把世界存盘", "Save the world now") },
  { text: "stop", hint: L("存盘并停止服务器", "Save and stop the server") },
  { text: "time set day", hint: L("天亮", "Make it day") },
  { text: "time set night", hint: L("天黑", "Make it night") },
  { text: "weather clear", hint: L("放晴", "Clear the sky") },
  { text: "weather rain", hint: L("下雨", "Make it rain") },
  { text: "difficulty peaceful", hint: L("难度改成和平", "Peaceful difficulty") },
  { text: "difficulty normal", hint: L("难度改成普通", "Normal difficulty") },
  { text: "gamemode creative ", hint: L("把一个人改成创造模式", "Give someone creative mode") },
  { text: "gamemode survival ", hint: L("把一个人改成生存模式", "Give someone survival mode") },
  { text: "tp ", hint: L("传送玩家", "Teleport a player") },
  { text: "give ", hint: L("给玩家物品", "Give a player items") },
  { text: "kick ", hint: L("把一个人请出去", "Kick a player") },
  { text: "ban ", hint: L("封禁一个人", "Ban a player") },
  { text: "pardon ", hint: L("解除封禁", "Lift a ban") },
  { text: "op ", hint: L("让一个人当管理员", "Make someone an operator") },
  { text: "deop ", hint: L("收回管理员权限", "Take operator rights away") },
  { text: "whitelist add ", hint: L("加进白名单", "Add to the whitelist") },
  { text: "whitelist list", hint: L("看白名单", "Show the whitelist") },
  { text: "seed", hint: L("看世界种子", "Show the world seed") },
  { text: "version", hint: L("看服务端版本", "Show the server version") },
  { text: "plugins", hint: L("列出装上的插件", "List the plugins") },
  { text: "plugins dev-restart", hint: L("插件开发重启：玩家不掉线", "Reload plugins, players stay") },
];
