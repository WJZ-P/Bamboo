import { go, replace, useRoute } from "../../app/route";
import { lively } from "../../ui";

/** 地址里写着的：展开哪个岛、回到哪一刻、打开哪份报告。 / What the address of this page can say. */
export interface Here {
  island: number | null;
  at: number | null;
  report: string | null;
}
const number = (text: string | undefined) => (text && Number.isFinite(Number(text)) ? Number(text) : null);

export function useHere(): Here {
  const { rest, query } = useRoute();
  return { island: number(rest[0]), at: number(query.at), report: query.report ?? null };
}

const parts = ({ island, at, report }: Here) => [
  ...(island === null ? [] : [island]),
  { ...(at !== null && { at: String(Math.round(at)) }), ...(report !== null && { report }) },
];
/** 改其中一样，别的留着。不留后退的脚印。 */
export const move = (here: Here, next: Partial<Here>) => replace("perf", ...parts({ ...here, ...next }));
/** 走过去，能后退回来；同时把历史那一块滚到眼前。 */
export function visit(here: Here, at: number) {
  if (here.at !== null) move(here, { at });
  else go("perf", ...parts({ ...here, at }));
  showPast();
}
/** 把历史那一块滚到眼前。 */
export const showPast = (gently = lively()) =>
  document.getElementById("perf-past")?.scrollIntoView({ block: "start", behavior: gently ? "smooth" : "auto" });
export const mapLink = (dim: string, x: number, z: number) => ["world", { dim, x: String(Math.round(x)), z: String(Math.round(z)) }] as const;
