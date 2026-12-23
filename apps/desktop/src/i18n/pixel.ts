import { formatPeople } from "./format.ts";
import { n, t } from "./language.ts";

/**
 * 用像素字写的全部句子：顶栏那一句状态，和画在地图、时间轴上的字。
 *
 * 像素字体按这个文件切：构建时把这里（注释以外）出现过的字挑出来，别的不打包。所以**要用 `<Pixel>` 写的
 * 句子都写在这里**，写在别处的字会换成系统字，一句话里两种字形。玩家名不用管：官方只让用看得见的 ASCII，
 * 那 95 个全都带着。服主起的名字、玩家说的话会是任何字，不要用像素字。
 *
 * Every sentence set in the pixel face. The build cuts the font down to the characters in this file,
 * so a sentence for `<Pixel>` has to live here. Player names are printable ASCII, which is always
 * included; anything people type freely must use the system face.
 */
export const pixel = {
  // ---------------------------------------------------------------- 顶栏：开着
  /** 一切正常，9 个人在玩。 */
  calm: (players: number) =>
    players === 0
      ? t("一切正常，还没人来", "All good, nobody on yet")
      : t(`一切正常，${players} 个人在玩`, `All good, ${n(players, "player")} on`),
  /** 哪几个人那边卡，别处不受影响。窄的地方用 `lagShort`。 */
  lag: (names: readonly string[], total = names.length) =>
    t(`${formatPeople(names, total)} 那边有点卡，别处正常`, `Slow near ${formatPeople(names, total)}, fine elsewhere`),
  lagShort: (name: string) => t(`${name} 那边有点卡`, `Slow near ${name}`),
  /** 整台都卡。 */
  lagAll: () => t("整个服务器都有点卡", "The whole server is slow"),
  /** 刚卡过，已经好了。`span` 是写好的长短：2 分钟。 */
  recovered: (span: string) => t(`刚才卡了 ${span}，现在正常`, `Was slow for ${span}, fine now`),
  frozen: () => t("世界停住了，谁都动不了", "The world is frozen"),

  // ---------------------------------------------------------------- 顶栏：没开着
  first: () => t("还没开过服", "Never started yet"),
  stopped: () => t("没开，朋友现在进不来", "Off. Friends can't join"),
  stoppedShort: () => t("没开", "Off"),
  starting: () => t("正在开服", "Starting"),
  stopping: () => t("正在存世界，存好就关", "Saving, then stopping"),
  restarting: () => t("正在重启", "Restarting"),
  /** 自己停了。`when` 是写好的时刻：昨天 03:12。 */
  failed: (when: string) => t(`${when} 自己停了`, `Stopped by itself, ${when}`),
  /** 上次没存完。 */
  unsaved: () => t("上次没存完就关了", "Last run ended before saving"),

  // ---------------------------------------------------------------- 顶栏：连不上
  offline: () => t("和服务器断开了，正在重连", "Connection lost, retrying"),
  loading: () => t("正在读取", "Loading"),

  // ---------------------------------------------------------------- 地图和时间轴
  spawn: () => t("出生点", "Spawn"),
  /** 末地现在没人。 */
  nobodyIn: (dimension: "overworld" | "nether" | "end" | "other") =>
    ({
      overworld: t("主世界现在没人", "Nobody in the Overworld"),
      nether: t("下界现在没人", "Nobody in the Nether"),
      end: t("末地现在没人", "Nobody in the End"),
      other: t("这里现在没人", "Nobody here"),
    })[dimension],
  /** 指针底下是哪一格。 */
  at: (x: number, z: number) => `x ${Math.floor(x)}  z ${Math.floor(z)}`,
};

/**
 * 句子里会填进来的字：时间、长短、日子、名字之间的顿号。字体也要带上它们。
 *
 * Characters that get filled in rather than written above: clock times, spans, days.
 */
export const PIXEL_EXTRA =
  "0123456789:.,-–、等人今天昨天明天年月日秒分钟小时 TodayYesterdayTomorrowJanFebMarAprMayJunJulAugSepOctNovDec";
