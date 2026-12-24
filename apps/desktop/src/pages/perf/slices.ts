import type { Counted, LagDetail, LagReport, LagSpot, surveyIsland } from "../../api";
import { formatMs, formatNumber, formatTenth, t } from "../../i18n";
import type { Isle } from "./isles";
import { costName, isWork, spotAt, thingName } from "./words";

/**
 * 饼图的一层：时间花在哪，点一块钻进去看它里面。只用后端真给的数，给不出的那块不能再钻。
 *
 * One level of the pie. Every number comes from the host; a slice it knows no more about cannot be opened.
 */
export interface Slice {
  key: string;
  name: string;
  value: number;
  open: boolean;
}
export interface Level {
  /** 这一层是什么，写在路径上。 */
  title: string;
  /** 一句话：这些数是什么。 */
  note: string;
  slices: readonly Slice[];
  say: (value: number) => string;
}
type Survey = Awaited<ReturnType<typeof surveyIsland>>;

export interface Facts {
  isles: readonly Isle[];
  report: LagReport | null;
  survey: Survey | null;
}

const MOST = 8;
const REST = "rest";
const times = (value: number) => formatNumber(value);

/** 最大的几块，剩下的合成一块。 / The largest few, the rest as one. */
function largest(slices: Slice[], rest: (count: number) => string) {
  const sorted = slices.filter(({ value }) => value > 0).sort((a, b) => b.value - a.value);
  if (sorted.length <= MOST) return sorted;
  const small = sorted.slice(MOST - 1);
  return [...sorted.slice(0, MOST - 1), { key: REST, name: rest(small.length), value: small.reduce((sum, { value }) => sum + value, 0), open: false }];
}

const merge = (lists: readonly (readonly Counted[])[]) => {
  const all = new Map<string, number>();
  for (const { id, count } of lists.flat()) all.set(id, (all.get(id) ?? 0) + count);
  return [...all].map(([id, count]): Slice => ({ key: id, name: thingName(id), value: count, open: false }));
};
const kinds = (count: number) => t(`另外 ${count} 种`, `${count} more kinds`);

function contents(title: string, spots: readonly LagSpot[], blocks: boolean): Level {
  return blocks
    ? { title, note: t("每刻动了几次", "How often each works per tick"), slices: largest(merge(spots.map((spot) => spot.blocks)), kinds), say: times }
    : { title, note: t("有多少个", "How many there are"), slices: largest(merge(spots.map((spot) => spot.kinds)), kinds), say: times };
}

const named = (list: readonly { name: string; ms: number }[]) => list.map(({ name, ms }): Slice => ({ key: name, name, value: ms, open: false }));

function costs(title: string, detail: LagDetail): Level {
  const inside = (kind: string) =>
    kind === "plugins" ? detail.plugins.length > 0
    : kind === "functions" ? detail.functions.length > 0
    : kind === "entities" ? detail.spots.some((spot) => spot.kinds.length)
    : (kind === "machines" || kind === "redstone") && detail.spots.some((spot) => spot.blocks.length);
  const known = detail.costs.reduce((sum, { ms }) => sum + ms, 0);
  const slices = detail.costs.map(({ kind, ms }): Slice => ({ key: kind, name: costName(kind), value: ms, open: inside(kind) }));
  // 没归到哪一类的也占着时间，不能当没有。 / Time without a kind is still time.
  if (detail.tickMs - known > detail.tickMs * 0.02) {
    const other = slices.find(({ key }) => key === "other");
    if (other) other.value += detail.tickMs - known;
    else slices.push({ key: "other", name: costName("other"), value: detail.tickMs - known, open: false });
  }
  return { title, note: t(`一刻 ${formatMs(detail.tickMs)}，花在这些事上`, `One tick takes ${formatMs(detail.tickMs)}, spent on these`), slices: largest(slices, kinds), say: formatMs };
}

/** 顺着 `path` 走下去，一层一个。走不通了就停在走得到的地方。 / The levels along the path, as far as it goes. */
export function levels({ isles, report, survey }: Facts, path: readonly string[]): Level[] {
  const now = report?.now ?? null;
  const all = !path[0]?.startsWith("island:") && now && now.island === null && isWork(now)
    ? costs(t("整个服务器", "The whole server"), now)
    : {
        title: t("所有的岛", "All islands"),
        note: t("每个岛一刻算多久。各算各的，互不拖累", "How long each island takes per tick. They do not slow each other"),
        slices: largest(isles.map((isle) => ({ key: `island:${isle.id}`, name: isle.name, value: isle.busyMs, open: true })), (count) => t(`另外 ${count} 个岛`, `${count} more islands`)),
        say: formatMs,
      };
  const out: Level[] = [all];
  if (!path.length) return out;
  const isle = isles.find(({ id }) => path[0] === `island:${id}`);
  let detail = now;
  let from = 0;
  if (path[0].startsWith("island:")) {
    if (!isle) return out;
    from = 1;
    detail = now && now.island === isle.id && isWork(now) ? now : null;
    if (detail) out.push(costs(isle.name, detail));
    else {
      const spots = survey?.spots ?? [];
      const busy = spots.reduce((sum, { ms }) => sum + ms, 0);
      const slices = spots.map((spot, index): Slice => ({ key: `spot:${index}`, name: spotAt(spot), value: spot.ms, open: spot.kinds.length > 0 || spot.blocks.length > 0 }));
      if (isle.busyMs > busy) slices.push({ key: "other", name: spots.length ? t("别的地方", "Everywhere else") : t("零零碎碎的事", "Bits and pieces"), value: isle.busyMs - busy, open: (survey?.kinds.length ?? 0) > 0 });
      out.push({ title: isle.name, note: t("最费时间的几处", "The spots that take the longest"), slices: largest(slices, (count) => t(`另外 ${count} 处`, `${count} more spots`)), say: formatMs });
    }
  }
  const next = path[from];
  const slice = out.at(-1)!.slices.find(({ key, open }) => key === next && open);
  if (!slice) return out;
  if (detail) {
    if (next === "plugins") out.push({ title: slice.name, note: t("每个插件一刻多久", "How long each plugin takes per tick"), slices: largest(named(detail.plugins), kinds), say: formatMs });
    else if (next === "functions") out.push({ title: slice.name, note: t("每个函数一刻多久", "How long each function takes per tick"), slices: largest(named(detail.functions), kinds), say: formatMs });
    else out.push(contents(slice.name, detail.spots, next !== "entities"));
  } else if (next.startsWith("spot:")) {
    const spot = survey!.spots[Number(next.slice(5))];
    out.push(contents(slice.name, [spot], spot.blocks.reduce((sum, { count }) => sum + count, 0) > spot.kinds.reduce((sum, { count }) => sum + count, 0)));
  } else {
    out.push({ title: t("整个岛上", "On the whole island"), note: t(`一共 ${formatNumber(survey!.entities)} 个`, `${formatNumber(survey!.entities)} in all`), slices: largest(merge([survey!.kinds]), kinds), say: times });
  }
  return out;
}

export const share = (part: number) => (part > 0 && part < 0.01 ? "<1%" : part < 0.1 ? `${formatTenth(part * 100)}%` : `${Math.round(part * 100)}%`);
