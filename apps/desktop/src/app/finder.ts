import type { Text } from "../api/text";
import { COMMANDS } from "../components/console/commands.ts";
import { L, language, t } from "../i18n/language.ts";
import { RULE_NAMES, SETTING_NAMES, type NamedSetting } from "../settings/names.ts";

/**
 * 全局搜索找什么、怎么排。只有字，不碰界面，Node 里能直接测。选了以后做什么在 `Search.tsx`。
 *
 * What the search finds and in which order. Words only; `Search.tsx` decides what choosing one does.
 */
export type Target =
  | { kind: "place"; to: readonly string[] }
  | { kind: "deed"; id: "start" | "stop" | "restart" | "backup" }
  | { kind: "setting"; key: NamedSetting }
  | { kind: "rule"; id: string }
  | { kind: "command"; line: string }
  | { kind: "player"; uuid: string; online: boolean };

export interface Entry {
  target: Target;
  name: string;
  /** 右边的灰字：是什么、在哪。 */
  hint: string;
}

interface Kept {
  target: Target;
  name: Text;
  hint: Text;
  /** 别的叫法，两种语言混着写，空格隔开。 / Other words for it. */
  words?: string;
}

const PAGE = L("页面", "Page");
const DEED = L("现在就做", "Do it now");
const SETTING = L("设置", "Setting");
const RULE = L("游戏规则", "Game rule");

const place = (to: string, zh: string, en: string, words = ""): Kept => ({ target: { kind: "place", to: to.split("/") }, name: L(zh, en), hint: PAGE, words });

const PLACES: readonly Kept[] = [
  place("home", "总览", "Overview", "主页 首页 地址 大事记 home address timeline"), // verbatim
  place("players", "玩家", "Players", "在线 名单 背包 传送 踢 kick inventory online"), // verbatim
  place("players/bans", "封禁名单", "Banned players", "黑名单 解封 外挂 作弊 ban ip cheat pardon"), // verbatim
  place("players/whitelist", "白名单里的人", "Whitelisted players", "谁能进来 allow list"), // verbatim
  place("players/operators", "管理员", "Operators", "op 权限 admin rights"), // verbatim
  place("world", "世界", "World", "地图 天气 时间 白天 晚上 出生点 边界 世界边界 下界 末地 存档 map weather time spawn border nether end"), // verbatim
  place("world/rules", "游戏规则", "Game rules", "规则 gamerule"), // verbatim
  place("world/backups", "备份", "Backups", "回档 恢复 存档 自动备份 restore rollback save"), // verbatim
  place("perf", "性能", "Performance", "卡 卡顿 延迟 内存 处理器 刻 tps mspt lag memory cpu"), // verbatim
  place("console", "控制台", "Console", "日志 命令 聊天 公告 报错 log chat command broadcast crash"), // verbatim
  place("plugins", "插件", "Plugins", "装插件 模组 mod addon install"), // verbatim
  place("settings", "设置", "Settings", "选项 配置 options config"), // verbatim
  place("settings/panel", "这个界面", "This window", "语言 声音 动效 设备 令牌 密码 language sound motion devices token password"), // verbatim
];

const deed = (id: "start" | "stop" | "restart" | "backup", zh: string, en: string, words: string): Kept =>
  ({ target: { kind: "deed", id }, name: L(zh, en), hint: DEED, words });
const DEEDS: readonly Kept[] = [
  deed("start", "启动服务器", "Start the server", "开服 打开 run"), // verbatim
  deed("restart", "重启服务器", "Restart the server", "定时重启 reboot"), // verbatim
  deed("backup", "现在备份", "Back up now", "存档 save"), // verbatim
  deed("stop", "停止服务器", "Stop the server", "关服 关掉 停服 shutdown quit"), // verbatim
];

/** 名字之外的叫法。 */
const OTHER_WORDS: Partial<Record<NamedSetting, string>> = {
  publicAddress: "公网 域名 ip domain public", // verbatim
  host: "ip 局域网 lan bind", // verbatim
  levelName: "存档 文件夹 folder", // verbatim
  motd: "名字 公告 介绍 图标 name icon", // verbatim
  maxPlayers: "人数 人满 slots full", // verbatim
  onlineMode: "盗版 离线 微软账号 cracked offline account", // verbatim
  whiteList: "谁能进来 外人 private", // verbatim
  gameMode: "创造 生存 冒险 creative survival", // verbatim
  difficulty: "和平 困难 怪物 peaceful hard", // verbatim
  viewDistance: "渲染距离 看多远 区块 chunks render", // verbatim
  simulationDistance: "区块 chunks", // verbatim
  spawnProtection: "出生点不能挖 spawn", // verbatim
  playerIdleTimeout: "踢出 afk kick", // verbatim
  hardcore: "一条命", // verbatim
  forwarding: "velocity bungeecord 群组服 proxy", // verbatim
  backupIntervalHours: "定时备份 多久 schedule", // verbatim
  backupKeep: "保留 份数", // verbatim
  logLevel: "debug 调试", // verbatim
  levelType: "超平坦 放大 flat amplified", // verbatim
};
const RULE_WORDS: Readonly<Record<string, string>> = {
  keep_inventory: "死了 掉东西 背包 物品 drop death", // verbatim
  mob_griefing: "苦力怕 炸 末影人 creeper explosion", // verbatim
  pvp: "打人 决斗 fight", // verbatim
  advance_time: "日夜 白天 时间停住 daylight cycle", // verbatim
  advance_weather: "下雨 晴天 weather cycle", // verbatim
  fire_spread_radius_around_player: "防火 烧 fire tick", // verbatim
  players_sleeping_percentage: "睡觉 一个人 跳过夜晚 sleep", // verbatim
  random_tick_speed: "随机刻 生长 庄稼 crops", // verbatim
  spawn_monsters: "怪物 刷怪", // verbatim
  spawn_mobs: "怪物 刷怪 动物 mob spawning", // verbatim
  command_blocks_work: "命令方块 command block", // verbatim
  tnt_explodes: "爆炸 炸 explosion", // verbatim
};

const FIXED: readonly Kept[] = [
  ...PLACES,
  ...DEEDS,
  ...Object.entries(SETTING_NAMES).map(([key, name]) => ({
    target: { kind: "setting" as const, key: key as NamedSetting }, name, hint: SETTING, words: `${key} ${OTHER_WORDS[key as NamedSetting] ?? ""}`,
  })),
  ...Object.entries(RULE_NAMES).map(([id, name]) => ({
    target: { kind: "rule" as const, id }, name, hint: RULE, words: `${id} ${id.replaceAll("_", " ")} ${RULE_WORDS[id] ?? ""}`,
  })),
];

/** 命中得多准，越小越好；没命中是 null。几个词要都有。 / Lower is better, null is no match. */
function rank(words: readonly string[], name: string, others: string) {
  let worst = 0;
  for (const word of words) {
    const at = name.indexOf(word);
    const how = at === 0 ? (name.length === word.length ? 0 : 1)
      : at > 0 ? (/[\s/:_]/.test(name[at - 1]) ? 2 : 3)
      : others.split(" ").some((other) => other.startsWith(word)) ? 4
      : others.includes(word) ? 5
      : null;
    if (how === null) return null;
    worst = Math.max(worst, how);
  }
  return worst;
}

const LIMIT = 24;
const ORDER: Record<Target["kind"], number> = { player: 0, place: 1, deed: 2, setting: 3, rule: 4, command: 5 };

export interface Person {
  uuid: string;
  name: string;
  online: boolean;
}

/**
 * `/` 开头只找命令；什么都没写时给页面和现在能做的事。
 *
 * `able` 是现在能做的几件事。`plugins` 是插件的命令。
 */
export function search(
  typed: string,
  { people, able, plugins }: {
    people: readonly Person[];
    able: readonly string[];
    plugins: readonly { text: string; hint: string }[];
  },
): Entry[] {
  const line = typed.trimStart();
  const commands = [...COMMANDS.map(({ text, hint }) => ({ text, hint: t(hint) })), ...plugins].map(
    ({ text, hint }): Entry => ({ target: { kind: "command", line: text }, name: `/${text.trimEnd()}`, hint }),
  );
  const fixed = FIXED.filter(({ target }) => target.kind !== "deed" || able.includes(target.id));
  const show = ({ target, name, hint }: Kept): Entry => ({ target, name: t(name), hint: t(hint) });
  if (line.startsWith("/")) {
    const asked = line.toLowerCase();
    const found = commands.filter(({ name }) => name.toLowerCase().startsWith(asked) && name.toLowerCase() !== asked.trimEnd());
    // 打全了的，照打的填进控制台。 / What was typed goes to the console as it is.
    const own: Entry[] = asked.length > 1
      ? [{ target: { kind: "command", line: line.slice(1) }, name: line, hint: t("填进控制台", "Fill in the console") }]
      : [];
    return [...own, ...found].slice(0, LIMIT);
  }
  const words = line.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) {
    return fixed.filter(({ target }) => target.kind === "deed" || (target.kind === "place" && target.to.length === 1)).map(show);
  }
  const other = language() === "zh" ? "en" : "zh";
  const hits: { entry: Entry; how: number; order: number }[] = [];
  const add = (entry: Entry, others: string) => {
    const how = rank(words, entry.name.toLowerCase(), others.toLowerCase());
    if (how !== null) hits.push({ entry, how, order: ORDER[entry.target.kind] });
  };
  for (const { uuid, name, online } of people) {
    add({ target: { kind: "player", uuid, online }, name, hint: online ? t("在玩", "Playing") : t("来过", "Not here now") }, "");
  }
  // 另一种语言的名字也搜得到：看英文攻略的人会打英文。 / Either language finds it.
  for (const kept of fixed) add(show(kept), `${kept.name[other]} ${kept.words ?? ""}`);
  for (const entry of commands) add(entry, `${entry.name.slice(1)} ${entry.hint}`);
  return hits
    .sort((a, b) => a.how - b.how || a.order - b.order)
    .slice(0, LIMIT)
    .map(({ entry }) => entry);
}
