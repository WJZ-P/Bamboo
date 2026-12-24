import type { LagCause, LagCost, LagDetail, LagPlace, LagReport, LagSpot } from "../../api";
import type { Text } from "../../api/text";
import { formatMs, formatNumber, formatPeople, L, language, n, t } from "../../i18n/index.ts";

/** 把数据说成人话：哪里、为什么、怎么办。 / Turns what was measured into where, why and what to do. */

const COSTS: Readonly<Record<LagCost, { name: Text; advice: Text }>> = {
  entities: { name: L("生物和掉落物", "Mobs and items"), advice: L("清掉或者分散一些生物、掉落物和矿车，刷怪塔、牧场先停一停", "Clear or spread out mobs, dropped items and minecarts, and pause mob farms") },
  redstone: { name: L("红石和方块变化", "Redstone and block changes"), advice: L("关掉一直在跑的红石钟、活塞机器和命令方块，也看看有没有水和岩浆在大片地流", "Turn off redstone clocks, piston machines and command blocks that never stop, and look for spreading water or lava") },
  machines: { name: L("漏斗、熔炉这类机器", "Hoppers, furnaces and the like"), advice: L("少放些漏斗，不用的给一个红石信号让它停下", "Use fewer hoppers, and stop idle ones with a redstone signal") },
  growth: { name: L("作物生长和刷怪", "Growth and spawning"), advice: L("把模拟距离调小，或者把规则 random_tick_speed 调回 3", "Lower the simulation distance, or set the rule random_tick_speed back to 3") },
  light: { name: L("算光照", "Light"), advice: L("多半是在大片改地形，做完就好", "Usually a large terrain edit. It passes once that is done") },
  functions: { name: L("数据包", "Data packs"), advice: L("数据包每刻做的事太多，先停用它，或者请作者改改", "A data pack does too much every tick. Disable it or ask its author") },
  plugins: { name: L("插件", "Plugins"), advice: L("更新或者先停用这个插件，再看看还卡不卡", "Update or disable the plugin and see whether it helps") },
  requests: { name: L("玩家的操作和命令", "Player actions and commands"), advice: L("看看是不是有人在用命令大片地改方块", "See whether someone is editing many blocks with commands") },
  sending: { name: L("把变化发给玩家", "Sending changes to players"), advice: L("一处的人和生物太多时会这样，视距调小一点会好些", "Happens with many players and mobs in one place. A lower view distance helps") },
  saving: { name: L("存盘", "Saving"), advice: L("存完就好。老是这样的话，把世界换到更快的硬盘上", "It passes. If it keeps happening, move the world to a faster disk") },
  chunks: { name: L("读区块", "Loading chunks"), advice: L("有人跑图时会这样，视距调小一点会好些", "Happens while someone explores. A lower view distance helps") },
  queue: { name: L("排队等 CPU", "Waiting for the CPU"), advice: L("同时忙的地方比 CPU 的核多：换核更多的机器，或者减少各处的生物和机器", "More areas are busy than there are cores. Get more cores, or fewer mobs and machines") },
  other: { name: L("别的", "Other"), advice: L("看不出是哪一类。把日志级别调到 DEBUG，带上日志告诉 Bamboo 的作者", "The kind is unknown. Set the log level to DEBUG and report it with the log") },
};
export const costName = (cost: LagCost) => t(COSTS[cost].name);

/** 是活太多，不是机器没让它跑。只有这时各类活占多少才有意义。 / Only then do the shares mean anything. */
export const isWork = (detail: LagDetail) => detail.causes.some(({ kind }) => kind === "work" || kind === "plugin" || kind === "function");

/** 一条原因，和该怎么办。 */
export function explain(cause: LagCause): { why: string; todo: string } {
  switch (cause.kind) {
    case "cpuElsewhere": {
      const percent = Math.round(cause.percent);
      return {
        why: cause.program
          ? t(`这台电脑的 CPU 被别的程序占了 ${percent}%，最多的是 ${cause.program}`, `Other programs use ${percent}% of this machine's CPU, most of it ${cause.program}`)
          : t(`这台电脑的 CPU 被别的程序占了 ${percent}%`, `Other programs use ${percent}% of this machine's CPU`),
        todo: t("关掉那些程序，或者给服务器单独一台机器。游戏里什么都不用改", "Close them, or give the server its own machine. Nothing in the game needs changing"),
      };
    }
    case "generating":
      return {
        why: t(`在生成新地形，还有 ${formatNumber(cause.chunks)} 个区块，CPU 占满了`, `New terrain is being generated, ${n(cause.chunks, "chunk")} to go, and the CPU is full`),
        todo: t("有人跑到没去过的地方就会这样，慢下来就好。常有人跑图的话，把视距调小一点", "It happens when someone reaches new land and passes when they slow down. If it is frequent, lower the view distance"),
      };
    case "starved":
      return {
        why: t("机器没有给服务器足够的 CPU 时间", "The machine does not give the server enough CPU time"),
        todo: t("电脑上没有别的程序在忙，多半是主机商限制了 CPU，或者内存不够、拿硬盘顶着。问问主机商，或者换大一点的配置", "Nothing else is busy, so the host probably caps the CPU, or memory ran out and the disk stands in. Ask the host or get a larger plan"),
      };
    case "diskSlow":
      return {
        why: t("硬盘太慢，服务器在等它", "The disk is slow and the server is waiting for it"),
        todo: t("把世界换到固态硬盘上，再看看是不是有别的程序在大量读写", "Move the world to an SSD, and see whether another program is using the disk"),
      };
    case "plugin":
      return { why: t(`插件 ${cause.name} 太花时间`, `The plugin ${cause.name} takes too long`), todo: t(COSTS.plugins.advice) };
    case "function":
      return {
        why: cause.name ? t(`数据包函数 ${cause.name} 太花时间`, `The data pack function ${cause.name} takes too long`) : t("数据包函数太花时间", "Data pack functions take too long"),
        todo: t(COSTS.functions.advice),
      };
    case "work": {
      const why = cause.cost === "queue" ? t("同时忙的地方太多，CPU 不够用", "Too many areas are busy at once for the CPU")
        : cause.cost === "other" ? t("这一刻要做的事太多", "There is too much to do in one tick")
        : cause.cost === "light" || cause.cost === "saving" || cause.cost === "chunks" || cause.cost === "sending"
          ? t(`${costName(cause.cost)}太花时间`, `${costName(cause.cost)} takes too long`)
          : t(`${costName(cause.cost)}太多了`, `Too much of this: ${costName(cause.cost).toLowerCase()}`);
      return { why, todo: t(COSTS[cause.cost].advice) };
    }
  }
}

const DIMENSIONS: Readonly<Record<string, Text>> = {
  "minecraft:overworld": L("主世界", "Overworld"), "minecraft:the_nether": L("下界", "Nether"), "minecraft:the_end": L("末地", "End"),
};
const bare = (id: string) => id.replace(/^minecraft:/, "");
export const dimensionName = (id: string) => (DIMENSIONS[id] ? t(DIMENSIONS[id]) : bare(id));

/** 常把服务器弄卡的东西叫什么。别的写注册名，在游戏里 F3+H 也看得到。英文就是注册名去掉下划线。 */
const NAMES: Readonly<Record<string, string>> = Object.fromEntries((
  "allay 悦灵 armor_stand 盔甲架 arrow 箭 bat 蝙蝠 bee 蜜蜂 blaze 烈焰人 boat 船 cat 猫 chicken 鸡 cod 鳕鱼 cow 牛 creeper 苦力怕 donkey 驴 drowned 溺尸 " + // verbatim
  "enderman 末影人 experience_orb 经验球 falling_block 下落的方块 fox 狐狸 frog 青蛙 ghast 恶魂 glow_squid 发光鱿鱼 goat 山羊 guardian 守卫者 hoglin 疣猪兽 " + // verbatim
  "hopper_minecart 漏斗矿车 horse 马 husk 尸壳 iron_golem 铁傀儡 item 掉落物 item_display 物品展示实体 block_display 方块展示实体 text_display 文字展示实体 item_frame 物品展示框 " + // verbatim
  "magma_cube 岩浆怪 minecart 矿车 chest_minecart 运输矿车 mooshroom 哞菇 painting 画 parrot 鹦鹉 phantom 幻翼 pig 猪 piglin 猪灵 pillager 掠夺者 player 玩家 rabbit 兔子 " + // verbatim
  "salmon 鲑鱼 sheep 绵羊 shulker 潜影贝 silverfish 蠹虫 skeleton 骷髅 slime 史莱姆 snow_golem 雪傀儡 spider 蜘蛛 cave_spider 洞穴蜘蛛 squid 鱿鱼 stray 流浪者 " + // verbatim
  "tnt 点燃的TNT tropical_fish 热带鱼 turtle 海龟 villager 村民 wandering_trader 流浪商人 witch 女巫 wither_skeleton 凋灵骷髅 wolf 狼 zombie 僵尸 zombie_villager 僵尸村民 " + // verbatim
  "zombified_piglin 僵尸猪灵 barrel 木桶 beehive 蜂箱 bee_nest 蜂巢 blast_furnace 高炉 brewing_stand 酿造台 chain_command_block 连锁型命令方块 command_block 命令方块 " + // verbatim
  "repeating_command_block 循环型命令方块 chest 箱子 comparator 红石比较器 crafter 合成器 dispenser 发射器 dropper 投掷器 furnace 熔炉 hopper 漏斗 lava 岩浆 lever 拉杆 " + // verbatim
  "moving_piston 移动中的活塞 observer 侦测器 piston 活塞 redstone_lamp 红石灯 redstone_torch 红石火把 redstone_wire 红石线 repeater 红石中继器 sculk_sensor 幽匿感测体 " + // verbatim
  "smoker 烟熏炉 spawner 刷怪笼 sticky_piston 黏性活塞 trapped_chest 陷阱箱 water 水" // verbatim
).split(" ").reduce<[string, string][]>((all, word, at, words) => (at % 2 ? [...all, [words[at - 1], word]] : all), []));
export const thingName = (id: string) => (language() === "zh" ? NAMES[bare(id)] : id.startsWith("minecraft:") && bare(id).replaceAll("_", " ")) || bare(id);

const things = (list: readonly { id: string; count: number }[]) => list.map(({ id, count }) => `${thingName(id)} ${formatNumber(count)}`).join(t("、", ", "));

/** 卡的是哪里。知道是哪个岛就用岛的名字。 */
export function placeName(place: LagPlace, island?: string) {
  if (place.kind !== "area") return t("整个服务器", "The whole server");
  const where = island ?? dimensionName(place.dimension);
  return place.players.length
    ? t(`${where}，${formatPeople(place.players, place.playerCount)}那一片`, `${where}, around ${formatPeople(place.players, place.playerCount)}`)
    : t(`${where}，没有人的一片`, `${where}, an area with nobody in it`);
}

/** 最费时间的一处有什么。 */
export function spotSays(spot: LagSpot): string {
  return [
    spot.entities > 0 && (spot.kinds.length
      ? t(`${formatNumber(spot.entities)} 个生物和东西：${things(spot.kinds)}`, `${n(spot.entities, "entity", "entities")}: ${things(spot.kinds)}`)
      : t(`${formatNumber(spot.entities)} 个生物和东西`, n(spot.entities, "entity", "entities"))),
    spot.blocks.length > 0 && t(`每刻在动的方块：${things(spot.blocks)}`, `blocks at work each tick: ${things(spot.blocks)}`),
  ].filter(Boolean).join(t("；", "; "));
}
export const spotAt = ({ x, y, z }: LagSpot) => `${x} ${y} ${z}`;

/** 和刻无关的：谁的网络差，硬盘慢不慢。 / Bad connections and slow disks, told apart from lag. */
export function sideNotes(report: LagReport): string[] {
  const notes: string[] = [];
  if (report.laggy.length) {
    const worst = formatMs(Math.max(...report.laggy.map(({ ms }) => ms)), true);
    notes.push(
      report.online >= 3 && report.laggy.length * 2 > report.online
        ? t(`一半以上的人延迟都高，最高 ${worst}，多半是服务器这边的网慢，查查上行带宽`, `More than half the players have a high ping, up to ${worst}. The server's own connection is probably slow; check its upload`)
        : t(`${formatPeople(report.laggy.map(({ name }) => name))}的延迟高，最高 ${worst}。是他自己的网慢，别人不受影响`, `High ping for ${formatPeople(report.laggy.map(({ name }) => name))}, up to ${worst}. It is their connection; nobody else is affected`),
    );
  }
  if (report.disk) notes.push(t(`硬盘很慢，读写一次要 ${formatMs(report.disk.ms, true)}，新区块会出来得慢`, `The disk is slow, ${formatMs(report.disk.ms, true)} per access, so new chunks appear late`));
  return notes;
}
