import { type KeyboardEvent, useState } from "react";
import styled from "styled-components";

import type { InventoryItem, PlayerInventory } from "../../api";
import { formatNumber } from "../../lib/format";
import { ItemArt } from "./ItemArt";
import { enchantmentName, itemName } from "./itemNames";

const Wrap = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 8px;
`;

/** 九格一排，窄屏上跟着缩。 */
const Rows = styled.div<{ $columns: number }>`
  display: grid;
  grid-template-columns: repeat(${({ $columns }) => $columns}, minmax(0, 46px));
`;

const Cell = styled.button`
  position: relative;
  display: grid;
  place-items: center;
  width: 100%;
  aspect-ratio: 1;
  padding: 0;
  overflow: hidden;
  border: 0;
  background: ${({ theme }) => theme.color.slot};
  box-shadow:
    inset 2px 2px 0 0 ${({ theme }) => theme.color.slotShade},
    inset -2px -2px 0 0 ${({ theme }) => theme.color.containerLight};
  cursor: default;

  & > img { width: 70%; image-rendering: pixelated; }
  &[data-held] { outline: 2px solid #ffffff; outline-offset: -2px; z-index: 1; }
  &:focus-visible { outline: 2px solid ${({ theme }) => theme.color.gold}; outline-offset: -2px; z-index: 1; }

  /* 指着的那格蒙一层白，和游戏里一样；里面的东西轻轻跳一下。 */
  &::after { content: ""; position: absolute; inset: 2px; background: #ffffff; opacity: 0; pointer-events: none; }
  @media (hover: hover) { &:hover::after { opacity: 0.35; } }
  @media (prefers-reduced-motion: no-preference) {
    & > img { transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring}; }
    &:is(button):hover > img { transform: scale(1.12); }
    &:is(button):active > img { transform: scale(0.94); }
  }
`;

const Count = styled.span`
  position: absolute;
  right: 3px;
  bottom: 1px;
  color: #ffffff;
  font-size: 16px;
  line-height: 16px;
  text-shadow: 2px 2px 0 #3f3f3f;
  pointer-events: none;
`;

/** 游戏里鼠标指着东西时那块深色的说明，这里固定在格子下面，手指点、键盘走到也一样看得到。 */
const Told = styled.p`
  min-height: 52px;
  padding: 5px 10px;
  border: 2px solid #2a0a5e;
  outline: 2px solid #16071f;
  outline-offset: 0;
  background: #16071f;
  color: #ffffff;
  line-height: 20px;
  overflow-wrap: anywhere;
  user-select: text;

  small { display: block; color: #b9b3c9; font-size: 14px; }
  [data-magic] { color: #55ffff; }
  [data-renamed] { font-style: italic; }
`;

type Held = InventoryItem | null | undefined;

const realName = (item: InventoryItem) =>
  itemName(item.id, item.renamed ? item.id.replace(/^minecraft:/, "").replaceAll("_", " ") : item.name);
const lore = (item: InventoryItem) => [
  item.renamed && realName(item),
  ...item.enchantments.map(({ id, level }) => enchantmentName(id, level)),
  item.durability && `耐久 ${formatNumber(item.durability.left)} / ${formatNumber(item.durability.max)}`,
].filter(Boolean).join("，");
const titleOf = (item: InventoryItem) => (item.renamed ? item.name : realName(item));

const EMPTY = { head: "头盔", chest: "胸甲", legs: "护腿", feet: "靴子", offhand: "副手" } as const;

/** 物品栏：背包加快捷栏加身上穿的，或者末影箱。空格子照样画，读的时候也不跳。 */
export function Bag({ bag, ender }: { bag: PlayerInventory | null; ender: boolean }) {
  const [at, setAt] = useState<string | null>(null);
  const cells = new Map((ender ? bag?.enderChest : bag?.items)?.map((item) => [item.slot, item]));
  const worn = (["head", "chest", "legs", "feet", "offhand"] as const).map((part) => [part, bag?.equipment[part]] as const);
  const all = new Map<string, Held>([
    ...(ender ? [] : worn.map(([part, item]) => [part as string, item as Held] as const)),
    ...Array.from({ length: ender ? 27 : 36 }, (_, slot) => [String(slot), cells.get(slot) as Held] as const),
  ]);
  const looked = at === null ? null : all.get(at);
  const first = [...all].find(([, item]) => item)?.[0];

  const cell = (key: string, empty = "空格子") => {
    const item = all.get(key);
    if (!item) return <Cell as="div" key={key} title={empty} />;
    const held = !ender && key === String(bag?.selected);
    return (
      <Cell key={key} type="button" data-cell data-held={held || undefined} tabIndex={(at ?? first) === key ? 0 : -1}
        aria-label={[titleOf(item), item.count > 1 && `${item.count} 个`, lore(item), held && "正拿在手上"].filter(Boolean).join("，")}
        onPointerEnter={() => setAt(key)} onFocus={() => setAt(key)} onClick={() => setAt(key)}>
        <ItemArt item={item} />
        {item.count > 1 && <Count aria-hidden>{item.count}</Count>}
      </Cell>
    );
  };
  // Tab 只停一次，进来以后方向键在有东西的格子之间走。 / One tab stop, arrows inside.
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const step = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -1, ArrowDown: 1 }[event.key];
    if (!step) return;
    event.preventDefault();
    const filled = [...event.currentTarget.querySelectorAll<HTMLElement>("[data-cell]")];
    filled[(filled.indexOf(document.activeElement as HTMLElement) + step + filled.length) % filled.length]?.focus();
  };
  const row = (from: number, to: number) => Array.from({ length: to - from }, (_, index) => cell(String(from + index)));
  return (
    <Wrap role="group" aria-label={ender ? "末影箱" : "背包"} onKeyDown={onKeyDown}>
      {!ender && <Rows $columns={9}>{worn.map(([part]) => cell(part, EMPTY[part]))}</Rows>}
      <Rows $columns={9}>{ender ? row(0, 27) : row(9, 36)}</Rows>
      {!ender && <Rows $columns={9}>{row(0, 9)}</Rows>}
      <Told aria-hidden>
        {looked ? <>
          <span data-magic={looked.enchantments.length > 0 || undefined} data-renamed={looked.renamed || undefined}>{titleOf(looked)}</span>
          {looked.count > 1 && ` × ${looked.count}`}
          <small>{lore(looked)}</small>
        </> : <small>{first === undefined ? (bag?.atMs ? "里面是空的。" : "") : "指着或者点一格，这里写它是什么。"}</small>}
      </Told>
    </Wrap>
  );
}
