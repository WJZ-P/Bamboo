import { fetchTile, isPanel } from "./panel";
import { invoke, native } from "./transport";

/**
 * 一个维度的俯视图有哪些区域（一个区域 512×512 格）。没去过的地方不在里面。
 * 服务器开着时是最近一次自动存盘的样子。
 *
 * Which regions of a dimension can be seen from above, 512×512 blocks each. With the server
 * running it shows the latest autosave.
 */
export interface MapIndex {
  dim: string;
  /** 能看的维度，主世界在最前。还没有世界时是空的。 / Empty without a world. */
  dims: string[];
  /** 换了世界、恢复了备份就变，手上的瓦片全作废。 / Changes with the world; drop every tile. */
  world: string;
  /** 版本变了就重新取那一块；0 是还没画出来。 / A new version means a new tile; 0 is not drawn. */
  regions: [x: number, z: number, version: number][];
  /** 还有几块在画。 */
  pending: number;
}

/**
 * 开着地图时隔几秒来问一次：问了才会看世界变没变、才会画，20 秒没人问就停。`pending` 不是 0 时
 * 一两秒一次，平时 5 到 10 秒一次就够。
 *
 * Ask every few seconds while the map is open. Asking is what looks for changes and draws them, and
 * it stops after 20 seconds without: every second or two while `pending`, otherwise every five to
 * ten.
 */
export const mapIndex = (dim: string) => invoke<MapIndex>("map_index", { dim });

/** 瓦片的比例：0 是 1 像素 1 格（512×512），1 是 4 格（128×128），2 是 16 格（32×32）。 */
export type MapLevel = 0 | 1 | 2;

/**
 * 一块瓦片，透明的是没去过。还没画好时是 null，过一会儿再问；要过的会先画。给的总是现在最新的，
 * `version` 是它在列表里的版本，照着记下就行。
 *
 * One tile; transparent means unexplored. Null while it is still being drawn, and asking moves it
 * to the front. The picture is always the latest; `version` is the one from the index.
 */
export async function mapTile(dim: string, level: MapLevel, x: number, z: number, version: number) {
  const tile = { dim, level, x, z, version };
  const bytes = isPanel ? await fetchTile(tile) : await native<ArrayBuffer>("map_tile", { tile });
  return bytes.byteLength ? createImageBitmap(new Blob([bytes], { type: "image/png" })) : null;
}
