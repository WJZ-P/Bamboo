import { useMemo } from "react";

import type { PlayerInfo } from "../../api";
import { formatNumber, t } from "../../i18n";
import { type IslandNow, type Living } from "../../state/frames";
import { islands, living } from "../../state/live";
import { players } from "../../state/players";
import { world } from "../../state/world";
import { dimensionName } from "./words";

/** 一个岛，加上人能认得的名字。 / An island with a name people recognise. */
export interface Isle extends IslandNow {
  name: string;
  /** 中间在哪；一块都没加载时不知道。 */
  at: { x: number; z: number } | null;
  people: readonly PlayerInfo[];
}

interface Spawn { dim: string; x: number; z: number }

const WAYS = () => [
  t("东", "east"), t("东南", "southeast"), t("南", "south"), t("西南", "southwest"), t("西", "west"), t("西北", "northwest"), t("北", "north"), t("东北", "northeast"),
];
/** 「西南边 960 格」：离出生点多远。别的维度没有出生点，写坐标。 / Distance from spawn, or plain coordinates elsewhere. */
export function whereabouts(dim: string, x: number, z: number, spawn: Spawn | undefined) {
  if (!spawn || spawn.dim !== dim) return `${dimensionName(dim)} ${Math.round(x)}, ${Math.round(z)}`;
  const [dx, dz] = [x - spawn.x, z - spawn.z];
  const far = Math.hypot(dx, dz);
  if (far < 200) return t("出生点附近", "Around spawn");
  const way = WAYS()[(Math.round(Math.atan2(dz, dx) / (Math.PI / 4)) + 8) % 8];
  const blocks = formatNumber(Math.round(far / 10) * 10);
  return t(`${way}边 ${blocks} 格`, `${blocks} blocks ${way}`);
}

/** 人都站在哪的正中间；没人就取加载着的那片。 */
function middle(island: IslandNow, byN: ReadonlyMap<number, Living>) {
  const spots = island.players.map((id) => byN.get(id)).filter((one) => one !== undefined);
  const from = spots.length ? spots : island.cells.map((cell) => ({ x: cell.x + 32, z: cell.z + 32 }));
  if (!from.length) return null;
  const mean = (pick: (one: { x: number; z: number }) => number) => from.reduce((sum, one) => sum + pick(one), 0) / from.length;
  return { x: Math.round(mean(({ x }) => x)), z: Math.round(mean(({ z }) => z)) };
}

const RANK = { stuck: 0, slow: 1, ok: 2 } as const;

/** 每秒一份。出事的在前，别的按编号，不会每秒换位置。 / Trouble first, the rest in a fixed order. */
export function useIsles(): readonly Isle[] {
  const byId = islands.use((view) => view.byId);
  const byN = living.use((view) => view.byN);
  const who = players.use((view) => view.byN);
  const spawn = world.use((view) => view.info?.spawn);
  return useMemo(
    () => [...byId.values()].map((island): Isle => {
      const at = middle(island, byN);
      return {
        ...island, at,
        name: at ? whereabouts(island.dim, at.x, at.z, spawn) : dimensionName(island.dim),
        people: island.players.map((id) => who.get(id)).filter((one) => one !== undefined),
      };
    }).sort((a, b) => RANK[a.state] - RANK[b.state] || a.id - b.id),
    [byId, byN, who, spawn],
  );
}
