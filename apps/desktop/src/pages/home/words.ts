import type { LagCause, LagDetail, LagPlace, TimelineEvent, Who } from "../../api";
import { hrefTo } from "../../app/route";
import { formatBytes, formatMs, formatPeople, formatSpan, L, n, t } from "../../i18n";
import { describe, fieldOf } from "../../settings/fields";
import { ruleName, SETTING_NAMES } from "../../settings/names";
import type { IconName } from "../../ui";

/** 总览上的句子：谁、在哪、为什么、发生了什么。后端只给数据，话在这里说。 */

const DIMS = {
  "minecraft:overworld": L("主世界", "the Overworld"),
  "minecraft:the_nether": L("下界", "the Nether"),
  "minecraft:the_end": L("末地", "the End"),
};
/** 数据包加的维度没有名字，照写它的 id。 */
export const dimName = (id: string) => (id in DIMS ? t(DIMS[id as keyof typeof DIMS]) : id);

/** 谁做的，放在句子里。`auto` 和 `system` 各处说法不一样，自己写。 */
export function whoName(who: Who) {
  switch (who.kind) {
    case "app":
      return t("桌面窗口", "The desktop app");
    case "panel":
      return t("网页面板", "The web panel");
    case "console":
      return t("控制台", "The console");
    case "auto":
      return t("服务器自己", "The server itself");
    case "system":
      return t("系统", "The system");
    case "player":
      return who.name;
  }
}

/** 中文句子里接在前面的人：玩家的名字多半是字母，后面空一格。 / Latin names want a space before Chinese. */
export const actor = (who: Who) => whoName(who) + (who.kind === "player" ? " " : "");

/** 英文句子中间的人：玩家的名字大小写不能动。 */
export const byWhom = (who: Who) => (who.kind === "player" ? who.name : whoName(who).toLowerCase());
/** 中文句子里的值：字母数字前后空一格，汉字不空。 */
const spaced = (value: string) => (/^[\x21-\x7e]/.test(value) ? ` ${value}` : value);

/** 哪里卡。有准地方给坐标，没有就说谁那边。 */
export function placeName(place: LagPlace, spot: { dimension: string; x: number; z: number } | null | undefined) {
  if (place.kind !== "area") return t("整台服务器", "the whole server");
  if (spot) return t(`${dimName(spot.dimension)} ${spot.x}, ${spot.z} 附近`, `the area around ${spot.x}, ${spot.z} in ${dimName(spot.dimension)}`);
  return place.playerCount
    ? t(`${formatPeople(place.players, place.playerCount)} 那边`, `the area around ${formatPeople(place.players, place.playerCount)}`)
    : dimName(place.dimension);
}

const WORK = {
  entities: L("生物和掉落物太多", "too many mobs and items"),
  redstone: L("红石和方块变化太多", "too much redstone and block change"),
  machines: L("漏斗、熔炉这类机器太多", "too many hoppers, furnaces and the like"),
  growth: L("作物生长和刷怪太忙", "busy crops and mob spawning"),
  light: L("在算大片光照", "a lot of light to work out"),
  functions: L("数据包做的事太多", "a data pack doing too much"),
  plugins: L("插件做的事太多", "a plugin doing too much"),
  requests: L("有人在大范围改方块", "someone changing many blocks"),
  sending: L("一处的人和生物太多，光是告诉大家就很忙", "too much going on in one place to send to everyone"),
  saving: L("在存盘", "saving"),
  chunks: L("在读地形", "loading terrain"),
  queue: L("同时忙的地方比处理器核多", "more busy areas than processor cores"),
  other: L("还看不出是什么", "the cause is not clear yet"),
};

export function causeName(cause: LagCause): string {
  switch (cause.kind) {
    case "cpuElsewhere":
      return cause.program
        ? t(`处理器被 ${cause.program} 占着`, `${cause.program} is using the processor`)
        : t("处理器被别的程序占着", "other programs are using the processor");
    case "generating":
      return t(`在生成新地形，还差 ${cause.chunks} 个区块`, `new terrain, ${n(cause.chunks, "chunk")} to go`);
    case "starved":
      return t("电脑没给够处理器时间", "the machine gives it too little processor time");
    case "diskSlow":
      return t("硬盘太慢", "a slow disk");
    case "plugin":
      return t(`插件 ${cause.name} 做的事太多`, `the plugin ${cause.name} is doing too much`);
    case "function":
      return cause.name ? t(`数据包函数 ${cause.name} 太费时`, `the data pack function ${cause.name} takes too long`) : t(WORK.functions);
    case "work":
      return t(WORK[cause.cost]);
  }
}

/** 正在卡，两句：哪里、为什么。 */
export const lagWords = (now: LagDetail) => ({
  place: placeName(now.place, now.spots[0]),
  cause: now.causes[0] ? causeName(now.causes[0]) : t(WORK.other),
});

const REFUSED = {
  whitelist: L("不在白名单里", "not on the whitelist"),
  banned: L("被封着", "banned"),
  full: L("人满了", "the server was full"),
  version: L("游戏版本不对", "wrong game version"),
  auth: L("正版账号没通过", "the account did not check out"),
  duplicate: L("同名的人已经在玩", "someone with that name is already on"),
  other: L("没能进来", "could not get in"),
};
function whyRefused({ reason, detail }: Extract<TimelineEvent, { kind: "refused" }>) {
  if (reason === "auth" && detail === "authservers_down") return t("连不上微软，核对不了账号", "Microsoft could not be reached to check the account");
  if (reason === "banned" && detail) return t(`被封着：${detail}`, `banned: ${detail}`);
  if (reason === "other" && detail) return detail;
  return t(REFUSED[reason]);
}

const LEFT = {
  quit: L("走了", "left"),
  kicked: L("被请出去了", "was kicked"),
  timeout: L("掉线了", "lost the connection"),
  error: L("出错断开了", "was disconnected by an error"),
  shutdown: L("停服时离开的", "left as the server stopped"),
};

const CRASHED = {
  error: L("服务器出错停了", "The server stopped with an error"),
  watchdog: L("服务器卡死，自己停了", "The server hung and stopped itself"),
  killed: L("服务器被强行关掉了", "The server was killed"),
  unsaved: L("停服时有东西没存进去", "The server stopped with something unsaved"),
};

const WORLD = {
  time: L("时间", "the time"), weather: L("天气", "the weather"), difficulty: SETTING_NAMES.difficulty, defaultMode: SETTING_NAMES.gameMode,
  autosave: L("自动存盘", "autosave"), spawn: L("出生点", "the world spawn"), border: L("世界边界", "the world border"),
};
const WEATHER = { clear: L("晴天", "clear"), rain: L("下雨", "rain"), thunder: L("雷雨", "a thunderstorm") };
const ROSTERS = {
  operators: L("管理员", "the operators"), whitelist: L("白名单", "the whitelist"), bans: L("封禁名单", "the ban list"), ipBans: L("IP 封禁名单", "the IP ban list"),
};

const onOff = (value: string) => (value === "true" ? t("开", "on") : value === "false" ? t("关", "off") : value);

/** 设置项存进大事记时是原文，这里变回它本来的类型再说。 */
function settingValue(what: string, raw: string) {
  const field = fieldOf(what);
  if (!field) return onOff(raw);
  if (field.control === "toggle") return describe(field, raw === "true");
  return describe(field, field.control === "number" || field.control === "slider" ? Number(raw) : raw);
}

function changed({ by, area, what, from, to }: Extract<TimelineEvent, { kind: "changed" }>) {
  const who = whoName(by);
  const whoZh = actor(by);
  if (area === "settings") {
    const name = what in SETTING_NAMES ? t(SETTING_NAMES[what as keyof typeof SETTING_NAMES]) : what;
    if (!from && !to) return t(`${whoZh}换了${name}`, `${who} changed ${name}`);
    return t(`${whoZh}把${name}从「${settingValue(what, from)}」改成了「${settingValue(what, to)}」`, `${who} changed ${name} from ${settingValue(what, from)} to ${settingValue(what, to)}`);
  }
  if (area === "rule") return t(`${whoZh}把规则「${ruleName(what).zh}」改成了${spaced(onOff(to))}`, `${who} set the rule "${ruleName(what).en}" to ${onOff(to)}`);
  const name = what in WORLD ? t(WORLD[what as keyof typeof WORLD]) : what;
  // 坐标和边长一长串，说改过就够了。 / Coordinates are noise here.
  if (what === "spawn" || what === "border") return t(`${whoZh}改了${name}`, `${who} changed ${name}`);
  const value = what === "weather" && to in WEATHER ? t(WEATHER[to as keyof typeof WEATHER])
    : what === "defaultMode" ? settingValue("gameMode", to)
    : what === "difficulty" ? settingValue("difficulty", to)
    : what === "time" ? clockOf(Number(to))
    : onOff(to);
  return t(`${whoZh}把${name}改成了${spaced(value)}`, `${who} set ${name} to ${value}`);
}

/** 游戏里几点：0 刻是早上六点。 */
function clockOf(ticks: number) {
  const minutes = Math.floor((((ticks + 6000) % 24_000) * 60) / 1000);
  return `${String(Math.floor(minutes / 60)).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;
}

export interface Told {
  icon: IconName;
  text: string;
  tone?: "good" | "bad" | "wait";
  /** 点它去哪。 */
  href?: string;
}

/** 一件大事说成一句话。 / One event in one sentence. */
export function tell(event: TimelineEvent): Told {
  switch (event.kind) {
    case "started":
      return { icon: "play", tone: "good", text: t(`开服了，用了 ${formatMs(event.tookMs)}（${whoName(event.by)}）`, `The server started in ${formatMs(event.tookMs)} (${byWhom(event.by)})`) };
    case "stopped":
      return { icon: "stop", text: t(`停服了，这次开了 ${formatSpan(event.ranMs)}（${whoName(event.by)}）`, `The server stopped after ${formatSpan(event.ranMs)} (${byWhom(event.by)})`) };
    case "crashed":
      return {
        icon: "warning", tone: "bad", href: hrefTo("perf"),
        text: t(CRASHED[event.reason]) + (event.online.length ? t(`，当时 ${formatPeople(event.online)} 在玩`, ` while ${formatPeople(event.online)} played`) : ""),
      };
    case "joined":
      return { icon: "head", tone: event.first ? "good" : undefined, href: hrefTo("players", event.uuid), text: event.first ? t(`${event.name} 第一次来`, `${event.name} joined for the first time`) : t(`${event.name} 来了`, `${event.name} joined`) };
    case "left":
      return {
        icon: "head", tone: event.reason === "error" || event.reason === "timeout" ? "wait" : undefined, href: hrefTo("players", event.uuid),
        text: t(`${event.name} ${LEFT[event.reason].zh}，玩了 ${formatSpan(event.stayedMs)}`, `${event.name} ${LEFT[event.reason].en} after ${formatSpan(event.stayedMs)}`)
          + (event.reason === "kicked" && event.detail ? t(`：${event.detail}`, `: ${event.detail}`) : ""),
      };
    case "refused": {
      const who = event.name ? t(`${event.name} `, event.name) : t("有人", "Someone");
      const times = event.times && event.times > 1 ? t(`，试了 ${event.times} 次`, `, ${event.times} tries`) : "";
      return { icon: "barrier", tone: "wait", href: event.uuid ? hrefTo("players", event.uuid) : undefined, text: t(`${who}想进来没进成：${whyRefused(event)}${times}`, `${who} was turned away: ${whyRefused(event)}${times}`) };
    }
    case "lag": {
      const where = placeName(event.place, event.spot);
      const why = causeName(event.cause);
      return {
        icon: "clock", tone: event.endedAtMs === null ? "bad" : "wait", href: event.endedAtMs === null ? hrefTo("perf") : hrefTo("perf", { at: String(event.atMs) }),
        text: event.endedAtMs === null
          ? t(`${where}正在卡：${why}`, `Lag now in ${where}: ${why}`)
          : t(`${where}卡了 ${formatSpan(event.endedAtMs - event.atMs)}：${why}`, `Lag for ${formatSpan(event.endedAtMs - event.atMs)} in ${where}: ${why}`),
      };
    }
    case "hitch":
      return { icon: "clock", href: hrefTo("perf", { at: String(event.atMs) }), text: t(`顿了一下，${formatMs(event.ms)}（${placeName(event.place, null)}）`, `A ${formatMs(event.ms)} hitch (${placeName(event.place, null)})`) };
    case "islandDead":
      return {
        icon: "warning", tone: "bad", href: hrefTo("perf"),
        text: t(`${dimName(event.dim)} ${event.x}, ${event.z} 附近出错停住了`, `The area around ${event.x}, ${event.z} in ${dimName(event.dim)} stopped with an error`)
          + (event.players.length ? t(`，${formatPeople(event.players)} 在那里`, `, with ${formatPeople(event.players)} there`) : ""),
      };
    case "backup":
      return event.ok
        ? { icon: "chest", tone: "good", href: hrefTo("world", "backups"), text: event.auto ? t(`自动备份好了，${formatBytes(event.bytes)}`, `Automatic backup done, ${formatBytes(event.bytes)}`) : t(`备份好了，${formatBytes(event.bytes)}`, `Backup done, ${formatBytes(event.bytes)}`) }
        : { icon: "chest", tone: "bad", href: hrefTo("world", "backups"), text: (event.auto ? t("自动备份没做成", "The automatic backup failed") : t("备份没做成", "A backup failed")) + (event.error ? t(`：${event.error.zh}`, `: ${event.error.en}`) : "") };
    case "restored":
      return { icon: "chest", href: hrefTo("world", "backups"), text: t(`${actor(event.by)}把世界恢复成了备份`, `${whoName(event.by)} restored the world from a backup`) + (event.keptAs ? t(`，原来的留成 ${event.keptAs}`, `; the old one is kept as ${event.keptAs}`) : "") };
    case "changed":
      return { icon: event.area === "settings" ? "gear" : event.area === "rule" ? "scroll" : "map", href: event.area === "settings" ? hrefTo("settings", fieldOf(event.what)?.group ?? "basic", event.what) : event.area === "rule" ? hrefTo("world", "rules") : hrefTo("world"), text: changed(event) };
    case "roster":
      return {
        icon: "shield", href: hrefTo("players", event.list === "ipBans" ? "bans" : event.list),
        text: event.add
          ? t(`${actor(event.by)}把 ${event.name} 加进了${ROSTERS[event.list].zh}`, `${whoName(event.by)} added ${event.name} to ${ROSTERS[event.list].en}`)
          : t(`${actor(event.by)}把 ${event.name} 从${ROSTERS[event.list].zh}里拿掉了`, `${whoName(event.by)} removed ${event.name} from ${ROSTERS[event.list].en}`),
      };
    case "plugin": {
      const { plugin, detail } = event;
      const said = {
        installed: L(`装上了插件 ${plugin}`, `Installed the plugin ${plugin}`), updated: L(`更新了插件 ${plugin}`, `Updated the plugin ${plugin}`),
        removed: L(`删掉了插件 ${plugin}`, `Removed the plugin ${plugin}`), on: L(`打开了插件 ${plugin}`, `Turned on the plugin ${plugin}`),
        off: L(`关掉了插件 ${plugin}`, `Turned off the plugin ${plugin}`), failed: L(`插件 ${plugin} 出错了`, `The plugin ${plugin} failed`),
      }[event.what];
      return { icon: "plugin", tone: event.what === "failed" ? "bad" : undefined, href: hrefTo("plugins", plugin), text: t(said) + (detail ? t(`：${detail}`, `: ${detail}`) : "") };
    }
    case "said":
      return { icon: "sign", href: hrefTo("console"), text: t(`${actor(event.by)}说：${event.text}`, `${whoName(event.by)} said: ${event.text}`) };
  }
}

