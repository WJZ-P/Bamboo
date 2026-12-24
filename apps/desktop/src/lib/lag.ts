import type { LagCause, LagCost, LagDetail, LagPlace, LagReport, LagSpot } from "../api/bamboo";

/** 每类活的叫法，和没有更具体的原因时该怎么办。 */
const COSTS: Record<LagCost, { name: string; advice: string }> = {
  entities: { name: "生物和掉落物", advice: "清掉或分散一部分生物、掉落物和矿车，刷怪塔、牧场先停一停。" },
  redstone: { name: "红石和方块变化", advice: "关掉一直在跑的红石钟、活塞机器或命令方块，也看看有没有水和岩浆在大片流动。" },
  machines: { name: "漏斗、熔炉这类机器", advice: "减少漏斗，或者给不用的漏斗通上红石信号让它停下。" },
  growth: { name: "作物生长和刷怪", advice: "把模拟距离调小，或者把 random_tick_speed 调回 3。" },
  light: { name: "光照计算", advice: "通常是在大片改地形，做完就好。" },
  functions: { name: "数据包", advice: "数据包每刻做的事太多，找作者优化，或者先停用它。" },
  plugins: { name: "插件", advice: "更新或先停用这个插件，再看看还卡不卡。" },
  requests: { name: "玩家操作和命令", advice: "看看是不是有人在用命令大范围改方块。" },
  sending: { name: "给玩家发送变化", advice: "同一处的人和生物太多时会这样，把视距调小一点会好些。" },
  saving: { name: "存档", advice: "存完就好；经常这样的话，把世界换到更快的硬盘上。" },
  chunks: { name: "读取区块", advice: "玩家跑图时会这样，把视距调小一点会好些。" },
  queue: { name: "排队等 CPU", advice: "同时忙的地方比 CPU 核多，换核更多的机器，或者减少各处的生物和机器。" },
  other: { name: "其他", advice: "查不出是哪一类。在「设置」里把日志级别调到 DEBUG，带上日志反馈给 Bamboo。" },
};

export const costName = (cost: LagCost) => COSTS[cost].name;

const WORKS = new Set<LagCause["kind"]>(["work", "plugin", "function"]);

/** 是活太多，不是机器没让它跑。只有这时各类活的占比和最重的地方才有意义。 */
export const isWork = (detail: LagDetail) => detail.causes.some((cause) => WORKS.has(cause.kind));

/** 一条原因的大白话和建议。 */
export function explain(cause: LagCause): { title: string; advice: string } {
  switch (cause.kind) {
    case "cpuElsewhere":
      return {
        title: `这台电脑的 CPU 被别的程序占着（${Math.round(cause.percent)}%）${
          cause.program ? `，最多的是 ${cause.program}` : ""
        }`,
        advice: "关掉那些程序，或者把服务器放到单独的机器上。游戏里不用改什么。",
      };
    case "generating":
      return {
        title: `正在生成新地形，CPU 占满了（还有 ${cause.chunks} 个区块）`,
        advice: "玩家跑到没去过的地方时会这样，慢下来就好。常有人跑图的话，把视距调小一点。",
      };
    case "starved":
      return {
        title: "机器没给服务器足够的 CPU 时间",
        advice: "电脑上没有别的程序在忙，多半是主机商限制了 CPU，或者内存不够、在用硬盘顶替。找主机商问问，或者换大一点的配置。",
      };
    case "diskSlow":
      return { title: "硬盘太慢，服务器在等它", advice: "把世界换到固态硬盘上，或者看看是不是有别的程序在大量读写。" };
    case "plugin":
      return { title: `插件 ${cause.name} 太花时间`, advice: COSTS.plugins.advice };
    case "function":
      return {
        title: cause.name ? `数据包函数 ${cause.name} 太花时间` : "数据包函数太花时间",
        advice: COSTS.functions.advice,
      };
    case "work":
      return cause.cost === "queue"
        ? { title: "同时忙的地方太多，CPU 不够用", advice: COSTS.queue.advice }
        : cause.cost === "other"
          ? { title: "这一刻要做的事太多", advice: COSTS.other.advice }
        : cause.cost === "plugins"
          ? { title: "有插件太花时间", advice: "在「插件」页看看哪个占用多，更新或先停用它。" }
          : { title: `${costName(cause.cost)}太多了`, advice: COSTS[cause.cost].advice };
  }
}

const DIMENSIONS: Record<string, string> = {
  "minecraft:overworld": "主世界",
  "minecraft:the_nether": "下界",
  "minecraft:the_end": "末地",
};
export const dimensionName = (id: string) => DIMENSIONS[id] ?? plain(id);

/** 常把服务器弄卡的东西；别的写注册名，服主在游戏里 F3+H 也看得到。 */
const NAMES: Record<string, string> = {
  allay: "悦灵", armor_stand: "盔甲架", bat: "蝙蝠", bee: "蜜蜂", blaze: "烈焰人", cat: "猫", chicken: "鸡", cod: "鳕鱼",
  cow: "牛", creeper: "苦力怕", drowned: "溺尸", enderman: "末影人", experience_orb: "经验球",
  falling_block: "下落的方块", glow_squid: "发光鱿鱼", goat: "山羊", guardian: "守卫者", hoglin: "疣猪兽",
  hopper_minecart: "漏斗矿车", horse: "马", iron_golem: "铁傀儡", item: "掉落物", item_display: "物品展示实体",
  item_frame: "物品展示框", magma_cube: "岩浆怪", minecart: "矿车", chest_minecart: "运输矿车", pig: "猪",
  piglin: "猪灵", rabbit: "兔子", salmon: "鲑鱼", sheep: "绵羊", shulker: "潜影贝", skeleton: "骷髅", slime: "史莱姆",
  snow_golem: "雪傀儡", spider: "蜘蛛", squid: "鱿鱼", tnt: "点燃的 TNT", turtle: "海龟", villager: "村民",
  witch: "女巫", wither_skeleton: "凋灵骷髅", wolf: "狼", zombie: "僵尸", zombie_villager: "僵尸村民",
  zombified_piglin: "僵尸猪灵",
  barrel: "木桶", beehive: "蜂箱", bee_nest: "蜂巢", blast_furnace: "高炉", brewing_stand: "酿造台",
  chain_command_block: "连锁型命令方块", command_block: "命令方块", repeating_command_block: "循环型命令方块",
  chest: "箱子", comparator: "红石比较器", crafter: "合成器", dispenser: "发射器", dropper: "投掷器",
  furnace: "熔炉", hopper: "漏斗", lava: "岩浆", lever: "拉杆", moving_piston: "移动中的活塞", observer: "侦测器",
  piston: "活塞", redstone_lamp: "红石灯", redstone_torch: "红石火把", redstone_wire: "红石线", repeater: "红石中继器",
  sculk_sensor: "幽匿感测体", smoker: "烟熏炉", spawner: "刷怪笼", sticky_piston: "黏性活塞", trapped_chest: "陷阱箱",
  water: "水",
};
const plain = (id: string) => id.replace(/^minecraft:/, "");
export const thingName = (id: string) => NAMES[plain(id)] ?? plain(id);

function people(names: string[], total = names.length) {
  const shown = names.slice(0, 3).join("、");
  return total > Math.min(names.length, 3) ? `${shown} 等 ${total} 人` : shown;
}

export function placeName(place: LagPlace) {
  if (place.kind !== "area") return "整个服务器";
  const where = dimensionName(place.dimension);
  return place.players.length > 0 ? `${where}里 ${people(place.players, place.playerCount)} 所在的一片` : `${where}里没有玩家的一片`;
}

/** 一处地方有什么，例如「812 只实体：牛 790、掉落物 22」。 */
export function spotContents(spot: LagSpot): string[] {
  const list = (things: { id: string; count: number }[]) =>
    things.map((thing) => `${thingName(thing.id)} ${thing.count}`).join("、");
  return [
    spot.entities > 0 && spot.kinds.length > 0 ? `${spot.entities} 个实体：${list(spot.kinds)}` : "",
    spot.blocks.length > 0 ? `在动的方块（每刻次数）：${list(spot.blocks)}` : "",
    spot.players.length > 0 ? `附近的玩家：${people(spot.players)}` : "",
  ].filter(Boolean);
}

/** 建议里说到的事在哪一页能做。 / Where the advice can be carried out. */
export function remedyOf(cause: LagCause): { page: "plugins" | "settings"; label: string } | null {
  const cost = cause.kind === "work" ? cause.cost : null;
  if (cause.kind === "plugin" || cost === "plugins") return { page: "plugins", label: "去看插件" };
  if (cause.kind === "generating" || cost === "chunks" || cost === "sending") return { page: "settings", label: "去调视距" };
  if (cost === "growth") return { page: "settings", label: "去调模拟距离" };
  if (cost === "other") return { page: "settings", label: "去调日志级别" };
  return null;
}

/** 插件、数据包这两类里最花时间的那一个是谁。 */
function worst({ plugins, functions }: LagDetail, kind: LagCost) {
  const most = (kind === "plugins" ? plugins : kind === "functions" ? functions : [])[0];
  return most ? `（最多的是 ${most.name}）` : "";
}

/** 占一刻至少 5% 的几类，最多四条。 */
export function topCosts(detail: LagDetail) {
  return detail.costs
    .map((cost) => ({ name: costName(cost.kind) + worst(detail, cost.kind), percent: Math.min(100, (cost.ms / Math.max(detail.tickMs, 0.001)) * 100) }))
    .filter((cost) => cost.percent >= 5)
    .slice(0, 4);
}

/** 和刻无关的提醒：谁的网络差、硬盘慢不慢。 */
export function sideNotes(report: LagReport): string[] {
  const notes: string[] = [];
  if (report.laggy.length > 0) {
    const names = people(report.laggy.map((player) => player.name));
    const worst = Math.max(...report.laggy.map((player) => player.ms));
    notes.push(
      report.online >= 3 && report.laggy.length * 2 > report.online
        ? `一半以上的玩家网络延迟都高（最高 ${worst} ms），多半是服务器这边的网络慢，检查上行带宽。`
        : `${names} 的网络延迟高（最高 ${worst} ms）。他们觉得卡是自己的网络问题，别人不受影响。`,
    );
  }
  if (report.disk) {
    notes.push(`硬盘很慢，一次读写要 ${Math.round(report.disk.ms)} ms，新区块会出来得慢。`);
  }
  return notes;
}

export function formatLasted(ms: number) {
  const seconds = Math.max(1, Math.round(ms / 1000));
  return seconds < 90 ? `${seconds} 秒` : `${Math.round(seconds / 60)} 分钟`;
}
