import { useEffect, useMemo, useState } from "react";
import styled from "styled-components";

import type { GameRule } from "../../api";
import { Glyph } from "../../art/Pix";
import { RULE_NOTES, ruleName, shortRule } from "../../settings/rules";
import { useServer } from "../../state/ServerContext";
import { errorText, toastStore } from "../../state/toastStore";
import { alterWorld, rules } from "../../state/world";
import { focusRing } from "../../theme/mixins";
import { Button, LinkButton, SearchBox, StateMessage, Switch } from "../ui";
import { Closed, NumberField, Stack } from "./parts";

/** 服主最常改的，放在最上面。 / What owners change most. */
const COMMON = [
  "keep_inventory", "mob_griefing", "tnt_explodes", "pvp", "players_sleeping_percentage", "allow_entering_nether_using_portals",
  "spawn_monsters", "spawn_phantoms", "advance_time", "advance_weather", "natural_health_regeneration", "command_blocks_work",
];
const GROUPS: readonly [GameRule["category"], string][] = [
  ["player", "玩家"], ["mobs", "生物"], ["spawning", "刷新"], ["drops", "掉落"],
  ["updates", "世界自己的变化"], ["chat", "聊天栏里说什么"], ["misc", "别的"],
];

const One = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 4px 16px;
  padding: 9px 0;
  border-top: 2px solid ${({ theme }) => theme.color.rule};
  &:first-child { border-top: 0; }
  small { display: block; color: ${({ theme }) => theme.color.textDim}; font-size: 14px; line-height: 20px; }
  small[data-tone] { color: ${({ theme }) => theme.color.gold}; }
`;

const Head = styled.h3`
  margin-bottom: 4px;
  color: ${({ theme }) => theme.color.green};
  font-size: 18px;
`;

const Fold = styled.button`
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  min-height: 40px;
  padding: 0 8px;
  border: 0;
  border-top: 2px solid ${({ theme }) => theme.color.rule};
  background: none;
  color: ${({ theme }) => theme.color.text};
  text-align: left;
  ${focusRing}
  &:hover { background: ${({ theme }) => theme.color.hover}; }
  span { margin-left: auto; color: ${({ theme }) => theme.color.textDim}; }
  @media (prefers-reduced-motion: no-preference) {
    svg { transition: transform ${({ theme }) => theme.motion.quick}ms ${({ theme }) => theme.motion.spring}; }
  }
  &[aria-expanded="true"] svg { transform: rotate(90deg); }
`;

const Inside = styled.div`
  padding: 0 8px 8px 26px;
`;

const word = (value: GameRule["value"]) => (typeof value === "number" ? String(value) : value ? "开" : "关");

/** 游戏规则：常用的在上面，其余按类收着；搜的时候全摊开。改了马上生效。 */
export function Rules() {
  const { value: list, error } = rules.useAnswer();
  const running = useServer().phase === "running";
  const [words, setWords] = useState("");
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  const byId = useMemo(() => new Map(list?.map((rule) => [shortRule(rule.id), rule])), [list]);
  if (!list) {
    return error != null ? <StateMessage icon="warning" title="规则读不出来" hint={errorText(error)}>
      <Button type="button" onClick={() => void rules.refresh()}>再试一次</Button>
    </StateMessage> : <p>正在读取…</p>;
  }
  if (!list.length) return <Stack><Closed /><StateMessage icon="scroll" title="还没有规则" hint="开服生成世界以后就能在这里改。" /></Stack>;

  const looked = words.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const found = looked.length ? list.filter(({ id }) => {
    const all = `${id} ${shortRule(id).replaceAll("_", " ")} ${ruleName(id)} ${RULE_NOTES[shortRule(id)] ?? ""}`.toLowerCase();
    return looked.every((part) => all.includes(part));
  }) : null;
  const known = new Set(GROUPS.map(([id]) => id));
  const show = (rule: GameRule) => <Rule key={rule.id} rule={rule} running={running} />;
  return (
    <Stack>
      <Closed />
      <SearchBox label="搜索规则" placeholder="找规则，例如 掉落、睡觉、pvp" value={words} onChange={setWords} />
      {found ? (found.length ? <div>{found.map(show)}</div>
        : <StateMessage icon="scroll" title="没有匹配的规则" hint="人数、视距、白名单这些在设置页里。" />) : <>
        <div>
          <Head>常用</Head>
          {COMMON.flatMap((id) => byId.get(id) ?? []).map(show)}
        </div>
        <div>
          {GROUPS.map(([id, name]) => {
            const inside = list.filter((rule) => !COMMON.includes(shortRule(rule.id)) && (rule.category === id || (id === "misc" && !known.has(rule.category))));
            const changed = inside.filter((rule) => rule.value !== rule.default).length;
            const shown = open.has(id);
            return inside.length > 0 && (
              <div key={id}>
                <Fold type="button" aria-expanded={shown} onClick={() => {
                  const next = new Set(open);
                  if (!next.delete(id)) next.add(id);
                  setOpen(next);
                }}>
                  <Glyph name="chevronRight" />{name}
                  <span>{inside.length} 条{changed > 0 && `，改过 ${changed} 条`}</span>
                </Fold>
                {shown && <Inside>{inside.map(show)}</Inside>}
              </div>
            );
          })}
        </div>
      </>}
    </Stack>
  );
}

const DONE_MS = 2400;

function Rule({ rule, running }: { rule: GameRule; running: boolean }) {
  /** 刚按下、还没回音的那个值。 */
  const [sent, setSent] = useState<GameRule["value"] | null>(null);
  const [done, setDone] = useState(false);
  useEffect(() => {
    if (!done) return;
    const timer = window.setTimeout(() => setDone(false), DONE_MS);
    return () => window.clearTimeout(timer);
  }, [done]);
  const name = ruleName(rule.id);
  const set = async (value: GameRule["value"]) => {
    setSent(value);
    setDone(false);
    try {
      await alterWorld({ kind: "rule", id: rule.id, value });
      setDone(true);
    } catch (reason) {
      toastStore.push({ kind: "error", title: `「${name}」没改成`, body: errorText(reason), icon: "warning" });
    }
    setSent(null);
  };
  const value = sent ?? rule.value;
  const note = RULE_NOTES[shortRule(rule.id)];
  return (
    <One>
      <div>
        {name}
        {note && <small>{note}</small>}
        {(done || value !== rule.default) && (
          <small data-tone="" role="status">
            {done && "生效了。"}
            {value !== rule.default && `原本是 ${word(rule.default)}。`}
            {value !== rule.default && running && sent === null && (
              <LinkButton type="button" aria-label={`把「${name}」改回去`} onClick={() => void set(rule.default)}>改回去</LinkButton>
            )}
          </small>
        )}
      </div>
      {typeof rule.value === "boolean"
        ? <Switch checked={value === true} aria-label={name} disabled={!running || sent !== null} onChange={(on) => void set(on)} />
        : <NumberField value={Number(value)} min={rule.min} max={rule.max} label={name} disabled={!running || sent !== null} onChange={(to) => void set(to)} />}
    </One>
  );
}
