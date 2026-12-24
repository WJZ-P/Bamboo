import { useMemo } from "react";

import type { InventoryItem, PlayerInventory } from "../../api";
import { errorText, formatList, formatNumber, n, t } from "../../i18n";
import type { Answer } from "../../state/store";
import { Ago, Button, Dim, Icon, type IconName, Slot, type SlotProps, Slots, Stack } from "../../ui";
import { ItemArt } from "./itemArt";
import { enchantmentName, itemName } from "./itemNames";

/** 附过魔的名字是青色，和游戏里一样；改过名、又没附魔的淡金色。 */
const MAGIC = "#55ffff";
const NAMED = "#ffe98a";

function slotOf(item: InventoryItem | null | undefined, held = false): SlotProps {
  if (!item) return {};
  const real = itemName(item.id, item.name);
  const lore = [
    ...(item.renamed ? [itemName(item.id, item.id.replace(/^minecraft:/, "").replaceAll("_", " "))] : []),
    ...item.enchantments.map(({ id, level }) => enchantmentName(id, level)),
  ];
  const note = [
    held && t("正拿在手上", "In their hand"),
    item.durability && t(
      `耐久 ${formatNumber(item.durability.left)} / ${formatNumber(item.durability.max)}`,
      `Durability ${formatNumber(item.durability.left)} / ${formatNumber(item.durability.max)}`,
    ),
  ].filter(Boolean);
  return {
    icon: <ItemArt item={item} />,
    name: item.renamed ? item.name : real,
    hue: item.enchantments.length ? MAGIC : item.renamed ? NAMED : undefined,
    lore: lore.length ? formatList(lore) : undefined,
    note: note.length ? note.join(t("，", ", ")) : undefined,
    count: item.count,
    selected: held,
  };
}

const ARMOUR = [["head", "helmet"], ["chest", "chestplate"], ["legs", "leggings"], ["feet", "boots"]] as const satisfies
  readonly (readonly [keyof PlayerInventory["equipment"], IconName])[];

/** 身上穿的四件，从头到脚。 */
export function Armour({ bag }: { bag: PlayerInventory | null }) {
  return (
    <Slots label={t("身上穿的", "Armour")} look="bag" columns={1}>
      {ARMOUR.map(([part]) => <Slot key={part} {...slotOf(bag?.equipment[part])} />)}
    </Slots>
  );
}

/** 另一只手里的。 */
export function Offhand({ bag }: { bag: PlayerInventory | null }) {
  return (
    <Slots label={t("另一只手", "Off hand")} look="bag" columns={1}>
      <Slot {...slotOf(bag?.equipment.offhand)} />
    </Slots>
  );
}

/** 背包和快捷栏，或者末影箱。空的格子照样画出来，还在读的时候也不跳。 */
export function Bag({ bag, ender }: { bag: PlayerInventory | null; ender: boolean }) {
  const cells = useMemo(() => new Map((ender ? bag?.enderChest : bag?.items)?.map((item) => [item.slot, item])), [bag, ender]);
  const row = (from: number, to: number) =>
    Array.from({ length: to - from }, (_, i) => <Slot key={i} {...slotOf(cells.get(from + i), !ender && from + i === bag?.selected)} />);
  if (ender) return <Slots label={t("末影箱", "Ender chest")} look="bag">{row(0, 27)}</Slots>;
  return (
    <Stack $gap={8}>
      <Slots label={t("背包", "Inventory")} look="bag">{row(9, 36)}</Slots>
      <Slots label={t("快捷栏", "Hotbar")} look="bag">{row(0, 9)}</Slots>
    </Stack>
  );
}

/** 这份背包是什么时候的、有没有读不出来的。都好好的就不说话。 */
export function BagNote({ answer, online, again }: { answer: Answer<PlayerInventory>; online: boolean; again: () => void }) {
  const { value: bag, error, loading } = answer;
  if (error && !bag) {
    return (
      <Stack $gap={8}>
        <p role="alert" style={{ color: "var(--bad)" }}>{t("背包没读出来：", "Could not read the inventory: ")}{errorText(error)}</p>
        <div><Button size="small" busy={loading} onClick={again}>{t("再读一次", "Try again")}</Button></div>
      </Stack>
    );
  }
  if (!bag) return <Dim role="status">{t("正在翻他的背包…", "Opening their inventory…")}</Dim>;
  if (bag.atMs === null) {
    return (
      <p role="alert" style={{ color: "var(--bad)" }}>
        {bag.damaged
          ? t("他的存档坏了，再前一份也读不出来，所以看不到有什么。别急着让他进来：先从备份里恢复。", "This save is damaged and so is the one before it, so there is nothing to show. Restore a backup before they join.")
          : t("他的存档读不出来，看不到有什么。", "This save cannot be read, so there is nothing to show.")}
      </p>
    );
  }
  const old = <Ago at={bag.atMs} />;
  const lines = [
    bag.damaged && <p key="damaged" style={{ color: "var(--bad)" }}><Icon name="warning" />{t(<>他的存档坏了，这是再前一份的样子（{old}）。</>, <>This save is damaged. This is the one before it ({old}).</>)}</p>,
    !bag.damaged && bag.source === "save" && (
      online
        ? <p key="old">{t(<>他那边没反应，这是上次存盘时的样子（{old}）。</>, <>No answer from where they are. This is from the last save ({old}).</>)}</p>
        : <Dim key="old">{t(<>他下线时的样子（{old}）。</>, <>As they left it ({old}).</>)}</Dim>
    ),
    bag.unreadable > 0 && <p key="lost">{t(`还有 ${bag.unreadable} 件东西读不出来，没画在上面。`, `${n(bag.unreadable, "more item")} could not be read and ${bag.unreadable === 1 ? "is" : "are"} not shown.`)}</p>,
  ].filter(Boolean);
  return lines.length ? <Stack $gap={4}>{lines}</Stack> : null;
}
