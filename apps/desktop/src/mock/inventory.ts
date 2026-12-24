import type { InventoryItem, InventorySlot, PlayerInventory } from "../api";
import { crowd, everyone } from "./players";
import { SLOW, siteAt } from "./sites";
import { HOUR, MINUTE, NAMES, params, refuse } from "./stage";

/**
 * 每个人身上带的，按 UUID 挑一套，同一个人每次都一样。各种情况都有：空手的、附了魔的、快坏的、改过名的，
 * 还有一个存档坏了的（TorchBug）。
 *
 * What everyone carries, chosen by UUID so it stays the same. Covers empty hands, enchantments, worn
 * tools, renamed items and one damaged save.
 */
const item = (id: string, name: string, count = 1, more: Partial<InventoryItem> = {}): InventoryItem => ({
  id: `minecraft:${id}`, name, count, renamed: false, enchantments: [], durability: null, ...more,
});
const worn = (left: number, max: number, enchantments: [string, number][] = [], more: Partial<InventoryItem> = {}) => ({
  durability: { left, max }, enchantments: enchantments.map(([id, level]) => ({ id: `minecraft:${id}`, level })), ...more,
});
const at = (...items: [slot: number, item: InventoryItem][]): InventorySlot[] => items.map(([slot, each]) => ({ slot, ...each }));

type Kit = Pick<PlayerInventory, "equipment" | "items" | "enderChest" | "selected">;
const BARE: PlayerInventory["equipment"] = { head: null, chest: null, legs: null, feet: null, offhand: null };

const KITS: readonly Kit[] = [
  {
    selected: 0,
    equipment: {
      head: item("diamond_helmet", "Diamond Helmet", 1, worn(302, 363, [["protection", 4], ["unbreaking", 3]])),
      chest: item("elytra", "Elytra", 1, worn(19, 432, [["mending", 1]])),
      legs: item("diamond_leggings", "Diamond Leggings", 1, worn(420, 495, [["protection", 4]])),
      feet: item("diamond_boots", "Diamond Boots", 1, worn(120, 429, [["feather_falling", 4]])),
      offhand: item("shield", "Shield", 1, worn(336, 336)),
    },
    items: at(
      [0, item("diamond_sword", "Night Watch", 1, worn(1400, 1561, [["sharpness", 5], ["looting", 3], ["mending", 1]], { renamed: true }))],
      [1, item("diamond_pickaxe", "Diamond Pickaxe", 1, worn(88, 1561, [["efficiency", 5], ["fortune", 3]]))],
      [2, item("bow", "Bow", 1, worn(200, 384, [["power", 4]]))],
      [4, item("torch", "Torch", 64)],
      [7, item("cooked_beef", "Steak", 38)],
      [8, item("water_bucket", "Water Bucket")],
      [9, item("cobblestone", "Cobblestone", 64)],
      [10, item("cobblestone", "Cobblestone", 64)],
      [11, item("iron_ingot", "Iron Ingot", 23)],
      [14, item("diamond", "Diamond", 7)],
      [18, item("oak_log", "Oak Log", 41)],
      [22, item("arrow", "Arrow", 64)],
      [27, item("potion", "Potion of Healing")],
      [35, item("enchanted_book", "Enchanted Book", 1, { enchantments: [{ id: "minecraft:silk_touch", level: 1 }] })],
    ),
    enderChest: at(
      [0, item("shulker_box", "Building", 1, { renamed: true })],
      [1, item("diamond_block", "Block of Diamond", 12)],
      [13, item("totem_of_undying", "Totem of Undying")],
    ),
  },
  {
    selected: 3,
    equipment: { ...BARE, head: item("iron_helmet", "Iron Helmet", 1, worn(12, 165)) },
    items: at(
      [0, item("stone_pickaxe", "Stone Pickaxe", 1, worn(31, 131))],
      [3, item("bread", "Bread", 9)],
      [9, item("dirt", "Dirt", 64)],
      [10, item("raw_iron", "Raw Iron", 14)],
    ),
    enderChest: [],
  },
  {
    selected: 5,
    equipment: BARE,
    items: at([5, item("bamboo", "Bamboo", 64)], [6, item("oak_sign", "Oak Sign", 16)], [9, item("bamboo", "Bamboo", 64)], [31, item("lapis_lazuli", "Lapis Lazuli", 52)]),
    enderChest: at([4, item("ender_pearl", "Ender Pearl", 16)]),
  },
  { selected: 0, equipment: BARE, items: [], enderChest: [] },
];

export const inventory = {
  player_inventory({ uuid }: { uuid: string }): PlayerInventory {
    const player = everyone().find((each) => each.uuid === uuid);
    if (!player) throw refuse("没有这个人的存档。", "There is no save of this player.");
    const index = Math.max(0, NAMES.indexOf(player.name));
    const online = crowd().some((each) => each.uuid === uuid);
    // 岛卡住了，那边的人只看得到上次存盘的；Alex 连存档都读不出来。 / A stuck island, and a save beyond reading.
    const stuck = online && params.lag === "stuck" && siteAt(index).id === SLOW;
    if (player.name === "Alex") {
      return { uuid, source: "save", atMs: null, ...KITS[3], unreadable: 0, damaged: true };
    }
    if (stuck) return { uuid, source: "save", atMs: Date.now() - 3 * MINUTE, ...KITS[0], unreadable: 0, damaged: false };
    return {
      uuid,
      source: online ? "live" : "save",
      atMs: online ? Date.now() : Date.now() - 5 * HOUR,
      ...KITS[index % 7 === 3 ? 3 : index % 3],
      unreadable: index === 1 ? 2 : 0,
      damaged: !online && index === 10,
    };
  },
};
