import type { InventoryItem, InventorySlot, PlayerInventory } from "../api";
import { MINUTE, refuse, seeded } from "./stage";

/** 一件东西：注册名、官方英文名、几个，后面随意补。 */
const thing = (id: string, name: string, count = 1, more: Partial<InventoryItem> = {}): InventoryItem => ({
  id: `minecraft:${id}`, count, name, renamed: false, enchantments: [], durability: null, ...more,
});
const worn = (left: number, max: number) => ({ durability: { left, max } });
const magic = (...list: [id: string, level: number][]) => ({
  enchantments: list.map(([id, level]) => ({ id: `minecraft:${id}`, level })),
});

const TOOLS = [
  thing("diamond_sword", "Bamboo's Edge", 1, { renamed: true, ...magic(["sharpness", 4], ["unbreaking", 3]), ...worn(1204, 1561) }),
  thing("diamond_pickaxe", "Diamond Pickaxe", 1, { ...magic(["fortune", 3], ["efficiency", 4], ["mending", 1]), ...worn(212, 1561) }),
  thing("iron_axe", "Iron Axe", 1, worn(250, 250)),
  thing("bow", "Bow", 1, { ...magic(["power", 3]), ...worn(40, 384) }),
];
const STUFF = [
  thing("torch", "Torch", 41), thing("bread", "Bread", 12), thing("stone", "Stone", 64), thing("water_bucket", "Water Bucket"),
  thing("apple", "Apple", 5), thing("cobbled_deepslate", "Cobbled Deepslate", 64), thing("diamond", "Diamond", 17),
  thing("oak_planks", "Oak Planks", 22), thing("bamboo_block", "Block of Bamboo", 9), thing("oak_sapling", "Oak Sapling", 7),
  thing("redstone_block", "Block of Redstone", 2), thing("ender_pearl", "Ender Pearl", 3), thing("iron_ingot", "Iron Ingot", 38),
  thing("cyan_wool", "Cyan Wool", 16), thing("birch_slab", "Birch Slab", 31), thing("potion", "Potion of Healing"),
  thing("enchanted_book", "Enchanted Book", 1, magic(["mending", 1])), thing("cooked_beef", "Steak", 24), thing("chest", "Chest", 3),
  thing("shulker_box", "Shulker Box"), thing("totem_of_undying", "Totem of Undying"), thing("arrow", "Arrow", 50),
];
const [HEAD, CHEST, LEGS, FEET] = [["helmet", 363], ["chestplate", 528], ["leggings", 495], ["boots", 429]].map(
  ([part, max]) => thing(`diamond_${part}`, `Diamond ${part}`, 1, { ...magic(["protection", 4]), ...worn(Number(max) - 90, Number(max)) }),
);

/** 从一堆里挑着放进格子，同一个人每次一样。 */
function fill(random: () => number, slots: readonly number[], chance: number): InventorySlot[] {
  return slots.filter(() => random() < chance).map((slot) => ({ slot, ...STUFF[Math.floor(random() * STUFF.length)] }));
}
const range = (from: number, to: number) => Array.from({ length: to - from }, (_, i) => from + i);

/**
 * 背包。`Lapis_Lin` 所在的岛没反应，看到的是三分钟前的存档；`Old_Friend` 的存档坏了，读的是再前一份；
 * `Alex` 两份都读不出来；`Steve` 身上什么都没有。
 */
export function inventoryOf(player: { uuid: string; name: string; online: boolean; lastSeenMs: number | null }): PlayerInventory {
  const { uuid, name, online, lastSeenMs } = player;
  const bare = { head: null, chest: null, legs: null, feet: null, offhand: null };
  const lost = name === "Alex";
  if (lost || name === "Steve") {
    return {
      uuid, source: "save", atMs: lost ? null : lastSeenMs, selected: 0, equipment: bare, items: [], enderChest: [], unreadable: 0, damaged: lost,
    };
  }
  const random = seeded(Number.parseInt(uuid.slice(0, 7), 16) + 1);
  const stuck = name === "Lapis_Lin";
  const damaged = name === "Old_Friend";
  return {
    uuid,
    source: online && !stuck ? "live" : "save",
    atMs: online ? Date.now() - (stuck ? 3 * MINUTE : 0) : lastSeenMs,
    selected: 0,
    equipment: { ...bare, head: HEAD, chest: CHEST, legs: LEGS, feet: random() < 0.6 ? FEET : null, offhand: random() < 0.5 ? thing("shield", "Shield", 1, worn(300, 336)) : null },
    items: [...TOOLS.map((tool, slot) => ({ slot, ...tool })), ...fill(random, range(4, 36), 0.6)],
    enderChest: fill(random, range(0, 27), 0.3),
    unreadable: damaged ? 2 : 0,
    damaged,
  };
}

export const noInventory = () => refuse("没有这个人的存档。", "There is no save of this player.");
