import styled from "styled-components";

import type { InventoryItem } from "../../api";
import { ITEMS, PALETTE } from "../../art/pixels";
import { INK, THINGS } from "../../art/things";
import { language } from "../../i18n";
import { itemName } from "./itemNames";

/**
 * 格子里画什么。不能用官方贴图，所以只有一套自己画的样子：工具、盔甲、锭、瓶子、方块，按材料换颜色；
 * 画不出来的写名字的头几个字。
 *
 * What a slot shows. Official textures are off limits, so there is one hand-drawn set of shapes tinted by
 * material, and the first letters of the name for anything without one.
 */
type Tint = readonly [light: string, middle: string, dark: string];

const TINTS: Record<string, Tint> = {
  diamond: ["#c4fcff", "#5fe3e8", "#1f9aa6"],
  netherite: ["#7d7380", "#524954", "#312b33"],
  iron: ["#f4f4f4", "#cfcfcf", "#8a8a8a"],
  gold: ["#fff3a0", "#f5c93c", "#b07a12"],
  copper: ["#ffc09a", "#d9774a", "#8f4526"],
  stone: ["#b4b4b4", "#8d8d8d", "#5f5f5f"],
  wood: ["#d9ad6c", "#a87a42", "#6b4a22"],
  leather: ["#c98a5a", "#9a5f36", "#633a1e"],
  chain: ["#d0d0d8", "#8d8d96", "#55555e"],
  white: ["#ffffff", "#e6e6ea", "#b0b0b8"],
  orange: ["#ffad5c", "#e87a1e", "#a04c0c"],
  magenta: ["#e58ad8", "#bf4ab0", "#7c2772"],
  light_blue: ["#9adcf5", "#4cb0dc", "#24749c"],
  yellow: ["#ffe98a", "#f2c22e", "#ac8010"],
  lime: ["#b8ee62", "#7cc22a", "#4b8012"],
  pink: ["#ffc6d6", "#ee90ac", "#b05a76"],
  gray: ["#74787e", "#4a4e54", "#2c3034"],
  light_gray: ["#c2c2bc", "#96968f", "#62625c"],
  cyan: ["#54c0c0", "#1f8a92", "#0f575e"],
  purple: ["#b070de", "#7c36b0", "#4c1c72"],
  blue: ["#6c84e6", "#3a4cb4", "#212c78"],
  brown: ["#a4764c", "#74492a", "#462a16"],
  green: ["#86ac42", "#567822", "#324a10"],
  red: ["#ee6a5c", "#b42a22", "#701410"],
  black: ["#4a4a54", "#26262c", "#101014"],
  deep: ["#76767e", "#4e4e56", "#2f2f35"],
  sand: ["#f3e8bc", "#dccb8e", "#a89558"],
  dirt: ["#a87e58", "#805838", "#533720"],
  leaf: ["#86c455", "#549030", "#30601a"],
  nether: ["#b0544c", "#742c2a", "#451614"],
  end: ["#f4f4c4", "#dcdc9c", "#a4a468"],
  sea: ["#a4dccc", "#62a898", "#356c62"],
  ice: ["#dcefff", "#a4c8f4", "#6c94cc"],
};

/** 木头各有各的颜色。 */
const WOODS: Record<string, Tint> = {
  oak: TINTS.wood, spruce: ["#a07a4a", "#74542e", "#473218"], birch: ["#f0e2b0", "#d0bd80", "#96844e"],
  jungle: ["#d0a078", "#a87450", "#6c4630"], acacia: ["#e08c58", "#b05e30", "#703818"], cherry: ["#fcd8d2", "#e4ada8", "#a87470"],
  dark_oak: ["#6e4c28", "#452c12", "#291907"], pale_oak: ["#f4ecec", "#dcd0d0", "#a09494"], mangrove: ["#a84c42", "#742e2c", "#48191a"],
  bamboo: ["#ecdc84", "#c4ac48", "#887424"], crimson: ["#a4506e", "#722e4a", "#461a2c"], warped: ["#4ca49c", "#2a7270", "#144846"],
};

const TOOL_TINTS: Record<string, string> = { wooden: "wood", golden: "gold", chainmail: "chain", turtle: "lime" };
/** 名字里有这些字的方块是什么颜色，先写的先算。 */
const BLOCKS: readonly (readonly [RegExp, string])[] = [
  [/deepslate|blackstone|basalt|bedrock|coal_block|sculk/, "deep"], [/obsidian/, "purple"], [/sandstone|^sand$|glowstone/, "sand"],
  [/red_sand|^bricks|terracotta/, "orange"], [/dirt|podzol|mud|farmland|clay/, "dirt"], [/leaves|moss|melon|hay|cactus/, "leaf"],
  [/nether|magma/, "nether"], [/end_stone/, "end"], [/prismarine/, "sea"], [/purpur|amethyst/, "purple"], [/ice$|glass/, "ice"],
  [/snow|quartz|bone_block|calcite|diorite/, "white"], [/pumpkin|jack_o/, "orange"], [/granite/, "brown"], [/slime|emerald/, "lime"],
  [/redstone|tnt/, "red"], [/lapis/, "blue"], [/diamond/, "diamond"], [/gold/, "gold"], [/iron/, "iron"], [/copper/, "copper"],
  [/netherite|debris/, "netherite"], [/honey|bookshelf|barrel|crafting|table|beehive|jukebox|note_block|composter/, "wood"],
  [/stone|andesite|tuff|gravel|furnace|smoker|piston|dispenser|dropper|observer|_ore$/, "stone"],
];
/** 一整块方块的样子才画成方块。 */
const SOLID = new RegExp(
  "(_block|_planks|_log|_wood|_stem|_hyphae|_ore|_leaves|_wool|_concrete(_powder)?|_terracotta|_glass|bricks|tiles|stone|_stairs|_slab|"
  + "granite|diorite|andesite|deepslate|tuff|basalt|dirt|sand|obsidian|calcite|prismarine|ice|copper|quartz)$|"
  + "^(podzol|mud|packed_mud|gravel|clay|glass|melon|pumpkin|carved_pumpkin|jack_o_lantern|glowstone|netherrack|soul_soil|barrel|crafting_table|"
  + "furnace|smoker|blast_furnace|jukebox|bookshelf|tnt|piston|sticky_piston|dispenser|dropper|observer|bedrock|ancient_debris|sculk|cactus|composter|beehive)$",
);

const AXE = [
  "................", "........kk......", ".......k12k.....", "......k112kdk...", ".....k1122dDk...", ".....k122dDk....", "......k2dD3k....", ".......dDk3k....",
  "......dDk.kk....", ".....dDk........", "....dDk.........", "...dDk..........", "..dDk...........", "..kk............", "................", "................",
];
const SHOVEL = [
  "................", "...........kkk..", "..........k112k.", ".........k1122k.", ".........k1223k.", "........kdk33k..", ".......kdDkkk...", "......kdDk......",
  ".....kdDk.......", "....kdDk........", "...kdDk.........", "..kdDk..........", ".kdDk...........", ".kDk............", "..k.............", "................",
];
const HOE = [
  "................", "......kkkk......", ".....k1122kk....", "......kkk22dk...", ".........kdDk...", "........kdDk....", ".......kdDk.....", "......kdDk......",
  ".....kdDk.......", "....kdDk........", "...kdDk.........", "..kdDk..........", ".kdDk...........", ".kDk............", "..k.............", "................",
];
const INGOT = [
  "................", "................", "................", "................", ".......kkkkkk...", ".....kk111112k..", "...kk11111122k..", "..k1111111223k..",
  "..k2111112233k..", "..k222222333k...", "..k22222233k....", "..k222233kk.....", "...kkkkkk.......", "................", "................", "................",
];
const NUGGET = [
  "................", "................", "................", "................", "................", "......kkkk......", ".....k1112k.....", "....k111223k....",
  "....k112233k....", ".....k2233k.....", "......kkkk......", "................", "................", "................", "................", "................",
];
const GEM = [
  "................", "................", "....kkkkkkkk....", "...k11111122k...", "..k1122222233k..", "..k1222222233k..", "...k12222233k...", "....k122233k....",
  ".....k1233k.....", "......k23k......", ".......kk.......", "................", "................", "................", "................", "................",
];
const BOTTLE = [
  "................", "......kkkk......", "......kddk......", "......kwwk......", "......kw.k......", ".....kkw.kk.....", "....kw....wk....", "...kw111112wk...",
  "...k11111122k...", "...k11111223k...", "...k11112233k...", "....k122233k....", ".....kkkkkk.....", "................", "................", "................",
];
const BOOK = [
  "................", "................", "....kkkkkkkkk...", "...k11111112k...", "..k11111112wk...", "..k11222112wk...", "..k11111112wk...", "..k11222112wk...",
  "..k11111112wk...", "..k11111112wk...", "..k2222222wwk...", "..kwwwwwwwwk....", "...kkkkkkkk.....", "................", "................", "................",
];
const BOW = [
  "................", "......kkkk......", ".....kd11Dkk....", "......kkkd1Dk...", ".........wkd1k..", "........w..kdDk.", ".......w....kdk.", "......w.....k1k.",
  ".....w......k1k.", "....w.......kDk.", "...w.......kdk..", "..w.......kd1k..", ".kwkkkkkkkd1Dk..", ".kd1ddddd1Ddk...", "..kkkkkkkkkk....", "................",
];
const ARROW = [
  "................", "...........kkkk.", "..........k112k.", "...........k22k.", "..........kdk2k.", ".........kDk.kk.", "........kdk.....", ".......kDk......",
  "......kdk.......", ".....kDk........", ".kkkkdk.........", ".kwwDk..........", "..kwwkk.........", "...kwwk.........", "....kkk.........", "................",
];
const MEAT = [
  "................", "................", ".....kkkkk......", "...kk11111kk....", "..k1112222112k..", "..k1222222221k..", ".k122233322221k.", ".k122322232221k.",
  ".k122232322221k.", ".k112223222211k.", "..k1122222211k..", "...k33111133k...", "....kkkkkkkk....", "................", "................", "................",
];
/** 斜着看的一块：上面亮、左边中、右边暗，带一点颗粒。 */
function cube(half: boolean) {
  const inside = (x: number, y: number) => {
    const dx = (x + 0.5) / 16 - 0.5;
    const dy = (y + 0.5) / 16;
    const edge = Math.abs(dx) / 2;
    const top = half ? 0.25 : 0;
    if (Math.abs(dx) > 0.46 || dy < top + edge + 0.02 || dy > 0.98 - edge) return ".";
    const grain = (x * 7 + y * 13 + ((x * y) % 5)) % 9 === 0;
    if (dy < top + 0.5 - edge) return grain ? "2" : "1";
    if (dx < 0) return grain ? "3" : "2";
    return grain ? "2" : "3";
  };
  const at = (x: number, y: number) => (x < 0 || y < 0 || x > 15 || y > 15 ? "." : inside(x, y));
  return Array.from({ length: 16 }, (_, y) =>
    Array.from({ length: 16 }, (_, x) => {
      const here = at(x, y);
      const rim = [at(x - 1, y), at(x + 1, y), at(x, y - 1), at(x, y + 1)].includes(".");
      return here !== "." && rim ? "k" : here;
    }).join(""),
  );
}
const CUBE = cube(false);
const HALF = cube(true);

/** `things.ts` 里的剑和盔甲是铁的、钻石的颜色，换成自己的三档。 */
const retint = (rows: readonly string[]) =>
  rows.map((row) => row.replace(/[at]/g, "1").replace(/[cs]/g, "2").replace(/[CS]/g, "3"));
const GEAR: Record<string, readonly string[]> = {
  sword: retint(THINGS.sword), pickaxe: retint(THINGS.pickaxe), axe: AXE, shovel: SHOVEL, hoe: HOE,
  helmet: retint(THINGS.helmet), chestplate: retint(THINGS.chestplate), leggings: retint(THINGS.leggings), boots: retint(THINGS.boots),
};
/** 桶里装着什么。 */
const FILLED: Record<string, string> = { water: "#4a90e2", lava: "#ff8a2a", milk: "#ffffff", powder_snow: "#e6f2ff" };

type Drawing = readonly [shape: string, rows: readonly string[], tint: Tint];

function drawing(id: string): Drawing | null {
  const gear = /^(\w+)_(sword|pickaxe|axe|shovel|hoe|helmet|chestplate|leggings|boots)$/.exec(id);
  if (gear) {
    const tint = TINTS[TOOL_TINTS[gear[1]] ?? gear[1]];
    return tint ? [gear[2], GEAR[gear[2]], tint] : null;
  }
  const bucket = /^(?:(\w+)_)?bucket$/.exec(id);
  if (bucket) {
    const inside = FILLED[bucket[1] ?? ""] ?? (bucket[1] ? "#4a90e2" : INK.q);
    return ["bucket", THINGS.bucket.map((row) => row.replace(/b/g, "1").replace(/n/g, "2")), [inside, inside, inside]];
  }
  const metal = /^(iron|gold|copper|netherite)_(ingot|nugget)$/.exec(id);
  if (metal) return [metal[2], metal[2] === "ingot" ? INGOT : NUGGET, TINTS[metal[1]]];
  const raw = /^raw_(iron|gold|copper)$/.exec(id);
  if (raw) return ["nugget", NUGGET, TINTS[raw[1]]];
  if (/^(brick|nether_brick|resin_brick)$/.test(id)) return ["ingot", INGOT, TINTS[id === "nether_brick" ? "nether" : "orange"]];
  const gem = { diamond: "diamond", emerald: "lime", lapis_lazuli: "blue", quartz: "white", amethyst_shard: "purple", coal: "black", charcoal: "black" }[id];
  if (gem) return ["gem", GEM, TINTS[gem]];
  if (id === "glass_bottle") return ["bottle", BOTTLE, TINTS.ice];
  if (/potion$|_bottle$|dragon_breath/.test(id)) {
    return ["bottle", BOTTLE, TINTS[id === "experience_bottle" ? "lime" : id === "honey_bottle" ? "yellow" : "magenta"]];
  }
  if (/book$/.test(id)) return ["book", BOOK, TINTS[id === "enchanted_book" ? "purple" : "leather"]];
  const plain = /^(enchanted_)?(golden_)?(apple)$/.exec(id);
  if (plain) return plain[2] ? ["apple", THINGS.apple.map((row) => row.replace(/r/g, "2").replace(/R/g, "3")), TINTS.gold] : ["apple", THINGS.apple, TINTS.red];
  if (id === "bow") return ["bow", BOW, TINTS.wood];
  if (/arrow$/.test(id)) return ["arrow", ARROW, TINTS.stone];
  if (id === "shield") return ["shield", ITEMS.shield, TINTS.iron];
  if (/_sapling$/.test(id)) return ["sapling", ITEMS.sapling, TINTS.leaf];
  if (/^(cooked_)?(beef|porkchop|mutton|chicken|rabbit)$/.test(id)) return ["meat", MEAT, id.startsWith("cooked_") ? TINTS.dirt : ["#ffc0b0", "#e87868", "#b04038"]];
  if (id === "bread") return ["bread", THINGS.bread, TINTS.wood];
  if (/^(\w+_)?torch$/.test(id)) return ["torch", THINGS.torch, TINTS.wood];
  if (/^(\w+_)?chest$/.test(id)) return ["chest", THINGS.chest, TINTS.wood];
  if (/map$/.test(id)) return ["map", THINGS.map, TINTS.wood];
  if (!SOLID.test(id)) return null;
  const rows = id.endsWith("_slab") ? HALF : CUBE;
  const shape = rows === HALF ? "slab" : "cube";
  const wood = Object.keys(WOODS).filter((name) => new RegExp(`(^|_)${name}_`).test(id)).sort((a, b) => b.length - a.length)[0];
  if (wood && !id.endsWith("_leaves")) return [shape, rows, WOODS[wood]];
  const dye = /^(light_blue|light_gray|white|orange|magenta|yellow|lime|pink|gray|cyan|purple|blue|brown|green|red|black)_(wool|concrete|terracotta|glazed|stained)/.exec(id);
  if (dye) return [shape, rows, TINTS[dye[1]]];
  const block = BLOCKS.find(([word]) => word.test(id));
  return block ? [shape, rows, TINTS[block[1]]] : null;
}

const pictures = new Map<string, string | null>();
/** 画成一张 16×16 的图，留着反复用。 */
function pictureOf(id: string) {
  const known = pictures.get(id);
  if (known !== undefined) return known;
  const found = drawing(id);
  let url: string | null = null;
  if (found) {
    const [shape, rows, [light, middle, dark]] = found;
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 16;
    const pen = canvas.getContext("2d");
    const inks: Record<string, string> = { ...(shape === "shield" || shape === "sapling" ? PALETTE : INK), 1: light, 2: middle, 3: dark };
    rows.forEach((row, y) =>
      [...row].forEach((char, x) => {
        if (!pen || !inks[char]) return;
        pen.fillStyle = inks[char];
        pen.fillRect(x, y, 1, 1);
      }),
    );
    url = canvas.toDataURL();
  }
  pictures.set(id, url);
  return url;
}

const Words = styled.span`
  display: grid;
  place-content: center;
  width: 100%;
  height: 100%;
  overflow: hidden;
  color: #ffffff;
  font-size: var(--tiny);
  line-height: 13px;
  text-align: center;
  text-shadow: 1px 1px 0 #000000;
  word-break: break-all;
  pointer-events: none;

  /* 右下角写着个数，字往上让。 */
  &[data-many] {
    place-content: start center;
    padding-top: 3px;
  }

  &:lang(zh) {
    font-size: 16px;
    line-height: 17px;
  }
`;

/* 用掉多少耐久，从绿到红的一道，和游戏里一样。 */
const Wear = styled.i`
  position: absolute;
  right: 6px;
  bottom: 4px;
  left: 6px;
  height: 4px;
  background: linear-gradient(var(--wear), var(--wear)) 0 0 / var(--left) 2px no-repeat #000000;
  pointer-events: none;
`;

/** 没有图的写几个字：中文两行各两个字，英文每个词取头几个字母。 */
function letters(name: string) {
  if (/\p{Script=Han}/u.test(name)) {
    const short = [...name.replace(/[（(].*/, "")].slice(0, 4);
    return [short.slice(0, 2).join(""), short.slice(2).join("")];
  }
  return name.replace(/ (of|the|on|a) /gi, " ").split(/\s+/).slice(0, 2).map((word) => word.slice(0, 6));
}

/** 一件东西画在格子里的样子。 */
export function ItemArt({ item }: { item: InventoryItem }) {
  const id = item.id.replace(/^minecraft:/, "");
  const url = pictureOf(id);
  const { durability } = item;
  const worn = durability && durability.left < durability.max ? durability.left / durability.max : null;
  const name = itemName(item.id, item.renamed ? id.replaceAll("_", " ") : item.name);
  return (
    <>
      {url ? (
        <img src={url} width={32} height={32} alt="" draggable={false} />
      ) : (
        <Words lang={language()} data-many={item.count > 1 ? "" : undefined}>
          {letters(name).map((line, index) => line && <span key={index}>{line}</span>)}
        </Words>
      )}
      {worn !== null && (
        <Wear style={{ "--left": `${Math.max(6, Math.round(worn * 100))}%`, "--wear": `hsl(${Math.round(worn * 120)} 100% 50%)` } as object} />
      )}
    </>
  );
}
