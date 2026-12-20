// The build packs these cells into one row; the browser samples them by name.
const flowers = ["poppy", "oxeye_daisy", "dandelion", "cornflower"];
export const plants = ["short_grass", ...flowers];
const shallow = ["coal_ore", "coal_ore", "iron_ore", "iron_ore", "copper_ore", "emerald_ore"];
const deep = ["deepslate_redstone_ore", "deepslate_redstone_ore", "deepslate_gold_ore",
  "deepslate_lapis_ore", "deepslate_diamond_ore"];
export const blocks = [...new Set([
  "grass_block_top", "grass_block_side", "dirt", "coarse_dirt", "dirt_path_top",
  "moss_block", "mossy_cobblestone", ...plants,
  "stone", "andesite", "granite", "tuff", "deepslate", "bedrock", ...shallow, ...deep,
])];

// Random access by world coordinate: drawing a strip again (or in a different
// order) never consumes another random number or shifts its neighbours.
export function world(seed) {
  function roll(x, y, channel) {
    let n = seed ^ Math.imul(x, 0x9e3779b1) ^ Math.imul(y, 0x85ebca77) ^ Math.imul(channel, 0xc2b2ae3d);
    n = Math.imul(n ^ (n >>> 16), 0x7feb352d);
    n = Math.imul(n ^ (n >>> 15), 0x846ca68b);
    return ((n ^ (n >>> 16)) >>> 0) / 4294967296;
  }

  // Interpolating between anchors keeps adjacent steps at most one block apart.
  function contour(x, band, channel) {
    const i = Math.floor(x / 4);
    const t = x / 4 - i;
    return Math.round(4 * ((1 - t) * roll(i, band, channel) + t * roll(i + 1, band, channel))) - 2;
  }

  function meadow(x, y) {
    const band = Math.floor(y / 16);
    const row = y - band * 16;
    const edge = 9 + contour(x, band, 1);
    const r = roll(x, y, 2);
    if (row === edge) return "grass_block_side";
    if (row === edge + 1 && r < 0.68) return r < 0.42 ? "dirt" : "coarse_dirt";
    if (row === 4 + contour(x, band, 3) && r < 0.74) return "dirt_path_top";
    if (r < 0.035) return "mossy_cobblestone";
    if (r < 0.12) return "moss_block";
    if (r < 0.23) return "short_grass";
    if (r < 0.32) return flowers[Math.floor(roll(x, y, 4) * flowers.length)];
    return "grass_block_top";
  }

  function rock(x, y) {
    const depth = y - 9 - contour(x, 0, 5);
    const ores = depth < 0 ? shallow : deep;
    const r = roll(x, y, 6);
    if (depth === -1 && r < 0.65) return "tuff";
    // A vein can extend right and down from its origin, even across strips.
    // Choose from the current stratum so stone ores never leak into deepslate.
    for (const [u, v] of [[x, y], [x - 1, y], [x, y - 1]]) {
      if (roll(u, v, 7) < 0.075 && ((u === x && v === y) || roll(x, y, 8) < 0.55)) {
        return ores[Math.floor(roll(u, v, 9) * ores.length)];
      }
    }
    if (depth >= 0) return r < 0.06 ? "tuff" : "deepslate";
    return r < 0.06 ? "granite" : r < 0.13 ? "andesite" : "stone";
  }

  return { meadow, rock, flip: (x, y) => roll(x, y, 10) < 0.5 };
}
