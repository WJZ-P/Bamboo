import { fetchTile, isPanel } from "./panel";
import { invoke, native } from "./transport";

/** 一个维度的俯视图有哪些区域（一个区域 512×512 格）。没去过的地方不在里面。 */
export interface MapIndex {
  dim: string;
  /** 能看的维度。 */
  dims: string[];
  /** 换了世界、恢复了备份就变，手上的瓦片全作废。 */
  world: string;
  /** 版本变了就重新取那一块。 / A new version means the tile changed. */
  regions: [x: number, z: number, version: number][];
  /** 还有几块在画。 */
  pending: number;
}

export const mapIndex = (dim: string) => invoke<MapIndex>("map_index", { dim });

/** 瓦片的比例：0 是 1 像素 1 格（512×512），1 是 4 格（128×128），2 是 16 格（32×32）。 */
export type MapLevel = 0 | 1 | 2;

/**
 * 一块瓦片，透明的是没去过。还没画好时是 null，过一会儿再问。
 *
 * One tile; transparent means unexplored. Null while it is still being drawn.
 */
export async function mapTile(dim: string, level: MapLevel, x: number, z: number, version: number) {
  const tile = { dim, level, x, z, version };
  const bytes = isPanel ? await fetchTile(tile) : await native<ArrayBuffer>("map_tile", { tile });
  return bytes.byteLength ? createImageBitmap(new Blob([bytes], { type: "image/png" })) : null;
}
