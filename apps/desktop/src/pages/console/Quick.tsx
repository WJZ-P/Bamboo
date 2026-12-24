import { useState } from "react";
import styled from "styled-components";

import type { Text } from "../../api/text";
import { L, t } from "../../i18n";
import { readList, writeList } from "../../state/prefs";
import { createStore } from "../../state/store";
import { Button, Choices, Dialog, Dim, Field, Grow, Icon, IconButton, type IconName, Input, Line, media, Slot, Slots, toast } from "../../ui";
import { send } from "./answers";

/** 一条常用的。`line` 末尾是空格的只填进输入框，等人写完。 / A trailing space means it is only filled in. */
interface Handy {
  name: string;
  line: string;
  icon: IconName;
}

const ICONS = ["terminal", "day", "night", "rain", "chest", "sign", "head", "sword", "pickaxe", "bread", "torch", "map"] as const satisfies readonly IconName[];
type HandyIcon = (typeof ICONS)[number];
const ICON_NAMES: Record<HandyIcon, Text> = {
  terminal: L("命令行", "Terminal"), day: L("太阳", "Sun"), night: L("月亮", "Moon"), rain: L("雨", "Rain"), chest: L("箱子", "Chest"),
  sign: L("告示牌", "Sign"), head: L("人头", "Head"), sword: L("剑", "Sword"), pickaxe: L("镐", "Pickaxe"), bread: L("面包", "Bread"),
  torch: L("火把", "Torch"), map: L("地图", "Map"),
};

/** 本来就有的几条，名字跟着语言走，存的时候只存编号。 / Built-in ones keep both languages. */
const GIVEN: Readonly<Record<string, { name: Text; line: Text; icon: IconName }>> = {
  day: { name: L("天亮", "Make it day"), line: L("/time set day", "/time set day"), icon: "day" },
  clear: { name: L("放晴", "Clear the sky"), line: L("/weather clear", "/weather clear"), icon: "sapling" },
  save: { name: L("存盘", "Save the world"), line: L("/save-all", "/save-all"), icon: "chest" },
  gather: { name: L("叫大家集合", "Call everyone"), line: L("来出生点集合！", "Everyone to spawn!"), icon: "sign" },
  list: { name: L("看谁在线", "Who is online"), line: L("/list", "/list"), icon: "head" },
};

const KEY = "bamboo.console.handy";
const MOST = 9;
/** 一条都不留也算数，所以空着时另记一个记号。 / An emptied row stays empty. */
const NONE = "none";
const stored = readList(KEY);
const handy = createStore<readonly string[]>(stored.length ? stored.filter((each) => each !== NONE) : Object.keys(GIVEN));
function keep(next: readonly string[]) {
  handy.set(next);
  writeList(KEY, next.length ? [...next] : [NONE]);
}
function open(each: string): Handy | null {
  const given = GIVEN[each];
  if (given) return { name: t(given.name), line: t(given.line), icon: given.icon };
  try {
    const { name, line, icon } = JSON.parse(each) as Handy;
    return typeof name === "string" && typeof line === "string" ? { name, line, icon: ICONS.includes(icon as HandyIcon) ? icon : "terminal" } : null;
  } catch {
    return null;
  }
}

const Bar = styled(Slots)`
  grid-auto-flow: column;
  grid-template-columns: none !important;
  grid-auto-columns: 60px;

  ${media.phone} {
    grid-auto-flow: row;
    grid-template-columns: repeat(auto-fill, minmax(48px, 1fr)) !important;

    & > * { width: 100%; height: 48px; }
  }
`;

const Kept = styled.ul`
  display: grid;
  gap: 4px;

  & > li {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 48px;
    padding: 2px 4px 2px 12px;
    background: rgb(0 0 0 / 0.1);
  }

  small {
    display: block;
    color: var(--dim);
    font-size: inherit;
  }
`;

/** 改常用的几条：删掉不用的，加上自己的。 */
function Edit({ first, onClose }: { first: string; onClose: () => void }) {
  const list = handy.use((value) => value);
  const [name, setName] = useState("");
  const [line, setLine] = useState(first);
  const [icon, setIcon] = useState<HandyIcon>("terminal");
  const [tried, setTried] = useState(false);
  const full = list.length >= MOST;
  const add = () => {
    setTried(true);
    if (!name.trim() || !line.trim() || full) return;
    keep([...list, JSON.stringify({ name: name.trim(), line: line.trimStart(), icon } satisfies Handy)]);
    toast({ title: t("放进格子里了", "Added to the slots"), text: name.trim(), icon });
    setName("");
    setLine("");
    setTried(false);
  };
  return (
    <Dialog
      title={t("常用的几条", "Handy commands")}
      icon={<Icon name="chest" />}
      note={t("点一下格子就发出去。命令末尾留一个空格，就只填进输入框，等你写完。", "One press sends it. End a command with a space to only fill it in and finish it yourself.")}
      width={560}
      onClose={onClose}
      onSubmit={add}
      actions={<Button type="submit" tone="bamboo" icon="plus" disabled={full}>{t("加进去", "Add")}</Button>}
    >
      <Kept aria-label={t("现在有的", "In the slots now")}>
        {list.map((each) => {
          const one = open(each);
          return one && (
            <li key={each}>
              <Icon name={one.icon} />
              <Grow>{one.name}<small>{one.line}</small></Grow>
              <IconButton size="small" icon="trash" label={t(`拿走「${one.name}」`, `Remove "${one.name}"`)} onClick={() => keep(list.filter((other) => other !== each))} />
            </li>
          );
        })}
      </Kept>
      {full
        ? <Dim>{t(`最多放 ${MOST} 条，先拿走一条`, `${MOST} at most. Remove one first`)}</Dim>
        : (
          <>
            <Field label={t("叫什么", "Name")} error={tried && !name.trim() && t("起个名字", "Give it a name")}>
              <Input value={name} onChange={setName} maxLength={24} placeholder={t("发新手礼包", "Starter kit")} />
            </Field>
            <Field label={t("发什么", "What to send")} note={t("/ 开头是命令，别的话说给大家听", "A leading / makes it a command, anything else is said to everyone")} error={tried && !line.trim() && t("写上要发的", "Write what to send")}>
              <Input value={line} onChange={setLine} placeholder="/give @a bread 16" />
            </Field>
            <Choices label={t("图标", "Icon")} look="icon" value={icon} onChange={setIcon} options={ICONS.map((value) => ({ value, icon: value, label: t(ICON_NAMES[value]) }))} />
          </>
        )}
    </Dialog>
  );
}

export function Quick({ off, onFill, typed }: { off: boolean; onFill: (text: string) => void; /** 最近发过的，加的时候先填上。 */ typed: () => string }) {
  const list = handy.use((value) => value);
  const [editing, setEditing] = useState<string | null>(null);
  return (
    <Line $gap={0}>
      <Bar label={t("常用的几条", "Handy commands")}>
        {list.map((each) => {
          const one = open(each);
          return one && (
            <Slot
              key={each}
              icon={one.icon}
              name={one.name}
              lore={one.line}
              disabled={off}
              onClick={() => (one.line.endsWith(" ") ? onFill(one.line) : void send(one.line))}
            />
          );
        })}
        <Slot icon="plus" name={t("改常用的几条", "Change these")} onClick={() => setEditing(typed())} />
      </Bar>
      {editing !== null && <Edit first={editing} onClose={() => setEditing(null)} />}
    </Line>
  );
}
