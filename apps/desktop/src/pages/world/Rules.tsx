import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import styled from "styled-components";

import type { GameRule } from "../../api";
import { errorText, L, n, t } from "../../i18n";
import { RULE_NAMES, ruleName } from "../../settings/names";
import { useRunning } from "../../state/server";
import { alterWorld, rules, world } from "../../state/world";
import { Block, Button, Dim, Empty, Fold, Lever, NumberInput, SearchInput, Skeleton, Stack, toast } from "../../ui";
import { Closed } from "./Closed";
import { RULE_NOTES } from "./ruleNotes";

const short = (id: string) => id.replace(/^minecraft:/, "");

/** 服主最常改的，放在最上面。 / What owners change most. */
const COMMON = [
  "keep_inventory", "mob_griefing", "tnt_explodes", "pvp", "players_sleeping_percentage", "allow_entering_nether_using_portals",
  "spawn_monsters", "spawn_phantoms", "advance_time", "advance_weather", "natural_health_regeneration", "command_blocks_work",
];
const GROUPS: readonly [GameRule["category"], ReturnType<typeof L>][] = [
  ["player", L("玩家", "Players")],
  ["mobs", L("生物", "Mobs")],
  ["spawning", L("刷新", "Spawning")],
  ["drops", L("掉落", "Drops")],
  ["updates", L("世界自己的变化", "How the world changes")],
  ["chat", L("聊天栏里说什么", "Chat")],
  ["misc", L("别的", "Everything else")],
];

const Grid = styled.div`
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(min(100%, 250px), 1fr));
  gap: 14px 18px;
`;

const One = styled.div`
  min-width: 0;
  padding: 4px;
  border: 2px solid transparent;

  &[data-asked] {
    border-color: var(--gold);
    background: rgb(255 216 61 / 0.1);
  }

  & > [data-number] {
    display: grid;
    gap: 6px;
    justify-items: start;
  }

  & > p {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0 10px;
    min-height: 34px;
    color: var(--gold);
  }

  & > p > [data-ok] {
    color: var(--green);
  }
`;

/** 58 条规则：常用的在上面，其余收着；搜的时候全摊开。 / All the rules, the common ones first. */
export function Rules({ asked }: { asked: string | undefined }) {
  const { value: list, error } = rules.useAnswer();
  const running = useRunning();
  const none = world.use((view) => view.info?.source === "none");
  const [words, setWords] = useState("");
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set());
  const byId = useMemo(() => new Map(list?.map((rule) => [short(rule.id), rule])), [list]);
  const wanted = asked && short(asked);
  const group = wanted && !COMMON.includes(wanted) ? byId.get(wanted)?.category : undefined;
  // 全局搜索点过来的那条：把它那一类打开。 / Opened from the search: unfold its group.
  useEffect(() => {
    if (!wanted) return;
    setWords("");
    if (group) setOpen((now) => new Set([...now, group]));
  }, [wanted, group]);

  if (!list) {
    if (!error) return <Skeleton rows={8} rowHeight={52} />;
    return <Stack><Closed /><Empty bad title={t("规则读不出来", "The rules cannot be read")} note={errorText(error)}><Button size="small" icon="restart" onClick={() => void rules.refresh()}>{t("再试一次", "Try again")}</Button></Empty></Stack>;
  }
  if (!list.length || none) {
    return <Stack><Closed /><Empty icon="scroll" title={t("还没有世界，也就还没有规则", "No world yet, so no rules either")} note={t("开服生成世界以后就能在这里改。", "They show up here once the first start has made a world.")} /></Stack>;
  }

  const show = (rule: GameRule) => <Rule key={rule.id} rule={rule} running={running} asked={short(rule.id) === wanted} />;
  const looked = words.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const found = looked.length ? list.filter(({ id }) => {
    const all = [id, short(id).replaceAll("_", " "), ...both(RULE_NAMES[short(id)]), ...both(RULE_NOTES[short(id)])].join(" ").toLowerCase();
    return looked.every((word) => all.includes(word));
  }) : null;
  const known = new Set(GROUPS.map(([id]) => id));
  return (
    <Stack>
      <Closed />
      <SearchInput label={t("找规则，比如 掉落、睡觉、pvp", "Find a rule: drops, sleep, pvp")} value={words} onChange={setWords} />
      {found ? (
        found.length ? <Grid>{found.map(show)}</Grid>
          : <Empty icon="scroll" title={t(`没有和「${words.trim()}」有关的规则`, `No rule matches "${words.trim()}"`)} note={t("有些在设置里，比如人数、视距、白名单。", "Some things are settings, such as the player limit, view distance or whitelist.")} />
      ) : (
        <>
          <Dim>{running ? t("改了马上生效，不用重启，跟着这个世界走。", "Changes apply at once, need no restart and stay with this world.") : null}</Dim>
          <Block title={t("常用的", "Common")}>
            <Grid>{COMMON.flatMap((id) => byId.get(id) ?? []).map(show)}</Grid>
          </Block>
          <div>
            {GROUPS.map(([id, name]) => {
              const inside = list.filter((rule) => !COMMON.includes(short(rule.id)) && (rule.category === id || (id === "misc" && !known.has(rule.category))));
              const changed = inside.filter((rule) => rule.value !== rule.default).length;
              return inside.length > 0 && (
                <Fold
                  key={id}
                  title={t(name)}
                  end={changed ? t(`${inside.length} 条，改过 ${changed} 条`, `${inside.length}, ${changed} changed`) : t(`${inside.length} 条`, n(inside.length, "rule"))}
                  open={open.has(id)}
                  onToggle={() => {
                    const next = new Set(open);
                    if (!next.delete(id)) next.add(id);
                    setOpen(next);
                  }}
                >
                  <Grid>{inside.map(show)}</Grid>
                </Fold>
              );
            })}
          </div>
        </>
      )}
    </Stack>
  );
}
const both = (text: { zh: string; en: string } | undefined) => (text ? [text.zh, text.en] : []);

const DONE_MS = 2400;

function Rule({ rule, running, asked }: { rule: GameRule; running: boolean; asked: boolean }) {
  const own = useRef<HTMLDivElement>(null);
  /** 刚按下、还没回音的那个值。 */
  const [sent, setSent] = useState<GameRule["value"] | null>(null);
  const [end, setEnd] = useState<"ok" | "bad" | null>(null);
  useEffect(() => {
    if (asked) own.current?.scrollIntoView({ block: "center" });
  }, [asked]);
  useEffect(() => {
    if (end !== "ok") return;
    const timer = window.setTimeout(() => setEnd(null), DONE_MS);
    return () => window.clearTimeout(timer);
  }, [end]);

  const name = t(ruleName(rule.id));
  const set = async (value: GameRule["value"]) => {
    setSent(value);
    setEnd(null);
    try {
      await alterWorld({ kind: "rule", id: rule.id, value });
      setEnd("ok");
    } catch (error) {
      setEnd("bad");
      toast.bad({ title: t(`「${name}」没改成`, `"${name}" was not changed`), text: errorText(error) });
    }
    setSent(null);
  };
  const text = RULE_NOTES[short(rule.id)];
  const note = text && t(text);
  const value = sent ?? rule.value;
  const word = (which: GameRule["value"]) => (typeof which === "number" ? String(which) : which ? t("开", "on") : t("关", "off"));
  const under: ReactNode[] = [
    end === "ok" && <span key="ok" data-ok="" role="status">{t("生效了", "In effect")}</span>,
    value !== rule.default && <span key="was">{t(`原本是 ${word(rule.default)}`, `Normally ${word(rule.default)}`)}</span>,
    value !== rule.default && running && sent === null && (
      <Button key="back" tone="link" aria-label={t(`把「${name}」改回去`, `Put "${name}" back`)} onClick={() => void set(rule.default)}>{t("改回去", "Put back")}</Button>
    ),
  ].filter(Boolean);
  return (
    <One ref={own} data-asked={asked ? "" : undefined}>
      {typeof rule.value === "boolean" ? (
        <Lever on={value === true} busy={sent !== null} invalid={end === "bad"} disabled={!running} note={note} onChange={(on) => void set(on)}>{name}</Lever>
      ) : (
        <div data-number="">
          <div>{name}{note && <><br /><Dim>{note}</Dim></>}</div>
          <NumberInput
            aria-label={name}
            value={Number(value)}
            min={rule.min ?? undefined}
            max={rule.max ?? undefined}
            invalid={end === "bad"}
            disabled={!running || sent !== null}
            onChange={(next) => void set(next)}
          />
        </div>
      )}
      {under.length > 0 && <p>{under}</p>}
    </One>
  );
}
