import type { LagCause, LagPlace, LagSpot, ServerSettings, TimelineEvent, Who } from "../api";
import type { Item } from "../art/Pix";
import { describeDefault, FIELDS } from "../settings/fields";
import { ruleName } from "../settings/rules";
import {
  DIFFICULTY_NAMES, dimensionName, formatBytes, formatPeople, formatSpan, MODE_NAMES, WEATHER_NAMES, worldTime,
} from "./format";

/** 把后端给的一件大事说成一句人话。后端只给数据，话都在这里。 / Words one timeline event. */
export interface Told {
  icon: Parameters<typeof Item>[0]["name"];
  text: string;
  tone?: "good" | "bad" | "wait";
}

const WHO = { app: "桌面窗口", panel: "网页面板", console: "控制台", auto: "服务器自己", system: "系统" } as const;
const whoName = (who: Who) => (who.kind === "player" ? who.name : WHO[who.kind]);
/** 接在前面的人。玩家的名字多半是字母，后面空一格。 */
const actor = (who: Who) => whoName(who) + (who.kind === "player" ? " " : "");
/** 句子里的值：字母数字前面空一格，汉字不空。 */
const spaced = (value: string) => (/^[\x21-\x7e]/.test(value) ? ` ${value}` : value);

function where(place: LagPlace, spot: LagSpot | null) {
  if (place.kind !== "area") return "整台服务器";
  if (spot) return `${dimensionName(spot.dimension)} ${spot.x} ${spot.z} 附近`;
  return place.playerCount ? `${formatPeople(place.players, place.playerCount)} 那边` : dimensionName(place.dimension);
}

const WORK = {
  entities: "生物和掉落物太多", redstone: "红石和方块变化太多", machines: "漏斗、熔炉这类机器太多", growth: "作物生长和刷怪太忙",
  light: "在算大片光照", functions: "数据包做的事太多", plugins: "插件做的事太多", requests: "有人在大范围改方块",
  sending: "一处的人和生物太多", saving: "在存盘", chunks: "在读地形", queue: "同时忙的地方比处理器核多", other: "还看不出是什么",
} as const;

function why(cause: LagCause) {
  switch (cause.kind) {
    case "cpuElsewhere": return `处理器被${cause.program ? ` ${cause.program} ` : "别的程序"}占着`;
    case "generating": return "在生成新地形";
    case "starved": return "电脑没给够处理器时间";
    case "diskSlow": return "硬盘太慢";
    case "plugin": return `插件 ${cause.name} 做的事太多`;
    case "function": return cause.name ? `数据包函数 ${cause.name} 太费时` : WORK.functions;
    case "work": return WORK[cause.cost];
  }
}

const REFUSED = {
  whitelist: "不在白名单里", banned: "被封禁了", full: "人满了", version: "游戏版本不对", auth: "正版账号没通过",
  duplicate: "同名的人已经在玩", other: "没能进来",
} as const;
function refused({ reason, detail }: Extract<TimelineEvent, { kind: "refused" }>) {
  if (reason === "auth" && detail === "authservers_down") return "连不上微软，核对不了账号";
  if (reason === "banned" && detail) return `被封禁了（${detail}）`;
  if (reason === "other" && detail) return detail;
  return REFUSED[reason];
}

const LEFT = { quit: "走了", kicked: "被踢出去了", timeout: "掉线了", error: "出错断开了", shutdown: "停服时离开了" } as const;
const CRASHED = {
  error: "服务器出错停了", watchdog: "服务器卡死，自己停了", killed: "服务器被强行关掉了", unsaved: "停服时有东西没存进去",
} as const;
const ROSTERS = { operators: "管理员", whitelist: "白名单", bans: "封禁名单", ipBans: "IP 封禁名单" } as const;
const WORLD: Record<string, string> = {
  time: "时间", weather: "天气", difficulty: "难度", defaultMode: "默认模式", autosave: "自动存盘", spawn: "出生点", border: "世界边界",
};

const onOff = (value: string) => (value === "true" ? "开" : value === "false" ? "关" : value);

/** 设置项记下来时是原文，变回它本来的类型再照设置页的说法写。 */
function settingValue(what: string, raw: string) {
  const field = FIELDS.find(({ key }) => key === what);
  if (!field) return onOff(raw);
  const value = field.control === "toggle" ? raw === "true"
    : field.control === "number" || field.control === "slider" ? Number(raw) : raw;
  return describeDefault(field, { [what]: value } as unknown as ServerSettings);
}

function changed({ by, area, what, from, to }: Extract<TimelineEvent, { kind: "changed" }>) {
  const who = actor(by);
  if (area === "settings") {
    const name = FIELDS.find(({ key }) => key === what)?.label ?? what;
    if (!from && !to) return `${who}换了${name}`;
    return `${who}把${name}从「${settingValue(what, from)}」改成了「${settingValue(what, to)}」`;
  }
  if (area === "rule") return `${who}把规则「${ruleName(what)}」改成了${spaced(onOff(to))}`;
  const name = WORLD[what] ?? what;
  // 坐标和边长一长串，说改过就够了。
  if (what === "spawn" || what === "border") return `${who}改了${name}`;
  const value = what === "time" ? worldTime(Number(to))
    : what === "weather" ? WEATHER_NAMES[to as "clear"]
    : what === "difficulty" ? DIFFICULTY_NAMES[to as "easy"]
    : what === "defaultMode" ? MODE_NAMES[to as "survival"]
    : onOff(to);
  return `${who}把${name}改成了${spaced(value ?? to)}`;
}

const PLUGIN = {
  installed: "装上了插件", updated: "更新了插件", removed: "删掉了插件", on: "打开了插件", off: "停用了插件", failed: "插件出错了：",
} as const;

export function tell(event: TimelineEvent): Told {
  switch (event.kind) {
    case "started": return { icon: "grass", tone: "good", text: `开服了（${whoName(event.by)}）` };
    case "stopped": return { icon: "grass", text: `停服了，这次开了 ${formatSpan(event.ranMs)}（${whoName(event.by)}）` };
    case "crashed":
      return { icon: "warning", tone: "bad", text: CRASHED[event.reason] + (event.online.length ? `，当时 ${formatPeople(event.online)} 在玩` : "") };
    case "joined":
      return event.first
        ? { icon: "head", tone: "good", text: `${event.name} 第一次来` }
        : { icon: "head", text: `${event.name} 来了` };
    case "left": {
      const note = event.reason === "kicked" && event.detail ? `：${event.detail}` : "";
      return {
        icon: "head", tone: event.reason === "error" || event.reason === "timeout" ? "wait" : undefined,
        text: `${event.name} ${LEFT[event.reason]}，玩了 ${formatSpan(event.stayedMs)}${note}`,
      };
    }
    case "refused": {
      const times = event.times && event.times > 1 ? `，试了 ${event.times} 次` : "";
      return { icon: "barrier", tone: "wait", text: `${event.name ? `${event.name} ` : "有人"}想进来没进成：${refused(event)}${times}` };
    }
    case "lag":
      return event.endedAtMs === null
        ? { icon: "clock", tone: "bad", text: `${where(event.place, event.spot)}正在卡：${why(event.cause)}` }
        : { icon: "clock", tone: "wait", text: `${where(event.place, event.spot)}卡了 ${formatSpan(event.endedAtMs - event.atMs)}：${why(event.cause)}` };
    case "hitch": return { icon: "clock", text: `${where(event.place, null)}顿了一下，${(event.ms / 1000).toFixed(1)} 秒` };
    case "islandDead":
      return {
        icon: "warning", tone: "bad",
        text: `${dimensionName(event.dim)} ${event.x} ${event.z} 附近出错停住了${event.players.length ? `，${formatPeople(event.players)} 在那里` : ""}`,
      };
    case "backup": {
      const name = event.auto ? "自动备份" : "备份";
      return event.ok
        ? { icon: "chest", tone: "good", text: `${name}好了，${formatBytes(event.bytes)}` }
        : { icon: "chest", tone: "bad", text: `${name}没做成${event.error ? `：${typeof event.error === "string" ? event.error : event.error.zh}` : ""}` };
    }
    case "restored": return { icon: "chest", text: `${actor(event.by)}用备份换回了以前的世界` };
    case "changed": return { icon: event.area === "settings" ? "gear" : event.area === "rule" ? "scroll" : "map", text: changed(event) };
    case "roster":
      return {
        icon: "shield",
        text: event.add
          ? `${actor(event.by)}把 ${event.name} 加进了${ROSTERS[event.list]}`
          : `${actor(event.by)}把 ${event.name} 从${ROSTERS[event.list]}里去掉了`,
      };
    case "plugin":
      return {
        icon: "plugin", tone: event.what === "failed" ? "bad" : undefined,
        text: `${PLUGIN[event.what]} ${event.plugin}${event.detail ? `（${event.detail}）` : ""}`,
      };
    case "said": return { icon: "sign", text: `${event.by.kind === "player" ? `${event.by.name} ` : "服务器"}说：${event.text}` };
  }
}
