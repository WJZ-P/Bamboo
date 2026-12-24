import { type ReactNode, useMemo, useState } from "react";

import type { Place } from "../../api";
import { formatDay, formatClock, formatList, n, t } from "../../i18n";
import { living } from "../../state/live";
import { players } from "../../state/players";
import { world } from "../../state/world";
import {
  ask, Choices, ConfirmDialog, Dim, Field, Head, Icon, Input, Line, NumberInput, PickList, SearchInput, Stack, Tick,
} from "../../ui";
import { banAll, kick, names, type Person, rank, teleport } from "./act";
import { dimensions, placeText, whereabouts } from "./words";

/** 要多填一两样才能做的：踢、封、传送。都能对几个人一起做。 / Kicking, banning and teleporting. */
export interface Doing {
  kind: "kick" | "ban" | "teleport";
  people: Person[];
}

export function DoingDialog({ doing, onClose }: { doing: Doing | null; onClose: () => void }) {
  if (!doing) return null;
  const props = { people: doing.people, onClose };
  if (doing.kind === "kick") return <KickDialog {...props} />;
  return doing.kind === "ban" ? <BanDialog {...props} /> : <TeleportDialog {...props} />;
}

interface Props {
  people: Person[];
  onClose: () => void;
}

const face = (people: Person[]): ReactNode => (people.length === 1 ? <Head id={people[0].uuid} size={48} /> : <Icon name="head" dots={3} />);
/** 几个人时把名字都写出来，多了只写前几个。 */
const everyone = (people: Person[]) => {
  if (people.length < 2) return undefined;
  const shown = people.slice(0, 8).map(({ name }) => name);
  const rest = people.length - shown.length;
  return rest ? t(`${shown.join("、")}，还有 ${rest} 人`, `${shown.join(", ")} and ${n(rest, "other")}`) : formatList(shown);
};

function KickDialog({ people, onClose }: Props) {
  const [reason, setReason] = useState("");
  return (
    <ConfirmDialog
      icon={face(people)}
      title={t(`把 ${names(people)} 踢出去`, `Kick ${names(people)}`)}
      note={everyone(people) ?? t("马上断开，还能再进来。", "Disconnected at once. They can come back.")}
      confirm={t("踢出去", "Kick")}
      onClose={onClose}
      onConfirm={() => kick(people, reason.trim())}
    >
      <Field label={t("告诉他为什么", "Tell them why")} note={t("可以不写。写了，断开时他会看到。", "Optional. Shown when they are disconnected.")}>
        <Input value={reason} onChange={setReason} maxLength={256} />
      </Field>
    </ConfirmDialog>
  );
}

const HOUR = 3_600_000;
const TERMS = { hour: HOUR, day: 24 * HOUR, week: 7 * 24 * HOUR, days: 0, forever: null } as const;
type Term = keyof typeof TERMS;

function BanDialog({ people, onClose }: Props) {
  const [reason, setReason] = useState("");
  const [term, setTerm] = useState<Term>("forever");
  const [days, setDays] = useState(30);
  const [withIp, setWithIp] = useState(false);
  const [done, setDone] = useState(0);
  const byUuid = players.use((view) => view.byUuid);
  const here = people.filter(({ uuid }) => byUuid.has(uuid)).length;
  const lasts = term === "days" ? days * 24 * HOUR : TERMS[term];
  const until = lasts === null ? null : Date.now() + lasts;
  return (
    <ConfirmDialog
      danger
      icon={face(people)}
      title={t(`封掉 ${names(people)}`, `Ban ${names(people)}`)}
      note={everyone(people)}
      confirm={t("按住封禁", "Hold to ban")}
      onClose={onClose}
      onConfirm={() => banAll(people, { reason: reason.trim(), untilMs: lasts === null ? null : Date.now() + lasts, withIp: withIp && here > 0 }, setDone)}
    >
      <Field
        label={t("封多久", "For how long")}
        note={
          until === null
            ? t("一直封着，直到你把他放出来。", "Until you unban them.")
            : t(`到${formatDay(until)} ${formatClock(until)} 自己放出来。`, `Ends by itself: ${formatDay(until)} ${formatClock(until)}.`)
        }
      >
        <Choices<Term>
          value={term}
          onChange={setTerm}
          options={[
            { value: "hour", label: t("1 小时", "1 hour") }, { value: "day", label: t("1 天", "1 day") },
            { value: "week", label: t("7 天", "7 days") }, { value: "days", label: t("自己定", "Custom") },
            { value: "forever", label: t("永久", "Forever") },
          ]}
        />
      </Field>
      {term === "days" && (
        <Field label={t("封几天", "How many days")} inline>
          <NumberInput value={days} onChange={setDays} min={1} max={3650} unit={t("天", "days")} />
        </Field>
      )}
      <Field label={t("为什么", "Why")} note={t("可以不写。写了，他进不来时会看到。", "Optional. Shown whenever they try to join.")}>
        <Input value={reason} onChange={setReason} maxLength={256} />
      </Field>
      {here > 0 ? (
        <Stack $gap={4}>
          <Tick on={withIp} onChange={setWithIp}>{t("连 IP 一起封", "Ban the IP address too")}</Tick>
          <Dim>
            {here < people.length
              ? t(`只对在线的 ${here} 个人有用。`, `Only for the ${here} online.`)
              : t("他换个账号也进不来；和他同住、同网络的人也一样。", "Stops their other accounts, and anyone else on the same network.")}
          </Dim>
        </Stack>
      ) : (
        <Dim>{t("不在线，不知道他的 IP，只能封账号。", "Not online, so the address is unknown. Only the account is banned.")}</Dim>
      )}
      {done > 0 && <Dim role="status">{t(`封到第 ${done + 1} 个，一共 ${people.length} 个`, `Banning ${done + 1} of ${people.length}`)}</Dim>}
    </ConfirmDialog>
  );
}

/** 一次最多列这么多个，再多就打名字找。 */
const LISTED = 40;
type Goal = "player" | "spawn" | "place";

function TeleportDialog({ people, onClose }: Props) {
  const list = players.use((view) => view.list);
  const moving = useMemo(() => new Set(people.map(({ uuid }) => uuid)), [people]);
  const others = list.filter(({ uuid }) => people.length > 1 || !moving.has(uuid));
  const [goal, setGoal] = useState<Goal>(others.length ? "player" : "spawn");
  const [query, setQuery] = useState("");
  const [to, setTo] = useState<string | null>(null);
  const [dim, setDim] = useState("minecraft:overworld");
  const [at, setAt] = useState({ x: "", y: "", z: "" });
  const spawn = world.use((view) => view.info?.spawn);
  const found = others.filter(({ name }) => name.toLowerCase().includes(query.trim().toLowerCase()));
  const target = to === null ? undefined : players.get().byUuid.get(to);
  const numbers = [at.x, at.y, at.z].map((text) => (text.trim() === "" ? NaN : Number(text)));
  const typed = [at.x, at.y, at.z].some((text) => text.trim() && Number.isNaN(Number(text)));
  const [x, y, z] = numbers;
  const place: Place = { dim, x, y, z };
  const go = () => {
    if (goal === "spawn") return teleport(people, "spawn", t("在出生点", "At spawn"));
    if (goal === "place") return teleport(people, { place }, placeText(place));
    // 要去找的那个人自己不用动。 / Whoever they go to stays put.
    const movers = people.filter(({ uuid }) => uuid !== to);
    return teleport(movers, { player: to ?? "" }, t(`在 ${target?.name} 身边`, `Next to ${target?.name}`));
  };
  return (
    <ConfirmDialog
      icon={face(people)}
      title={t(`把 ${names(people)} 传送到…`, `Teleport ${names(people)}`)}
      note={everyone(people)}
      confirm={t("传送", "Teleport")}
      blocked={goal === "player" ? !target : goal === "place" && numbers.some(Number.isNaN)}
      onClose={onClose}
      onConfirm={go}
    >
      <Choices<Goal>
        label={t("去哪里", "Where to")}
        value={goal}
        onChange={setGoal}
        options={[
          { value: "player", label: t("到谁身边", "To a player"), disabled: !others.length },
          { value: "spawn", label: t("出生点", "Spawn") },
          { value: "place", label: t("坐标", "Coordinates") },
        ]}
      />
      {goal === "player" && (
        <>
          {others.length > 8 && <SearchInput label={t("找名字", "Find a name")} value={query} onChange={setQuery} />}
          <PickList
            label={t("到谁身边", "To whom")}
            value={target ? to : null}
            onChange={setTo}
            options={found.slice(0, LISTED).map(({ uuid, name, n: number }) => {
              const now = living.get().byN.get(number);
              return { value: uuid, label: name, head: uuid, note: now && whereabouts(now, spawn) };
            })}
          />
          {found.length > LISTED && <Dim>{t(`还有 ${found.length - LISTED} 个人，打名字找。`, `${n(found.length - LISTED, "more player")}. Type a name to find them.`)}</Dim>}
          {found.length === 0 && <Dim>{t("在线的人里没有这个名字。", "Nobody online has that name.")}</Dim>}
        </>
      )}
      {goal === "spawn" && <Dim>{spawn ? placeText(spawn) : t("世界的出生点。", "The spawn of the world.")}</Dim>}
      {goal === "place" && (
        <>
          <Choices label={t("哪个维度", "Dimension")} value={dim} onChange={setDim} options={dimensions()} />
          <Line $nowrap>
            {(["x", "y", "z"] as const).map((axis) => (
              <Field key={axis} label={axis.toUpperCase()}>
                <Input
                  mono
                  inputMode="text"
                  value={at[axis]}
                  invalid={at[axis].trim() !== "" && Number.isNaN(Number(at[axis]))}
                  onChange={(text) => {
                    // 贴进来「-742 68 388」就拆开填。 / Pasting all three fills all three.
                    const parts = text.trim().split(/[\s,，]+/);
                    setAt(parts.length === 3 ? { x: parts[0], y: parts[1], z: parts[2] } : { ...at, [axis]: text });
                  }}
                />
              </Field>
            ))}
          </Line>
          <Dim>
            {typed
              ? t("坐标只能是数字。", "Coordinates are numbers.")
              : t("照这个高度放下，不会自己找落脚的地方：太高会摔，太低会卡在土里。", "They land at exactly this height: too high and they fall, too low and they are stuck.")}
          </Dim>
        </>
      )}
    </ConfirmDialog>
  );
}

/** 给管理员、撤掉管理员，先问一句。 / Asks before giving or taking operator rights. */
export const askRank = (people: Person[], add: boolean) =>
  ask({
    icon: face(people),
    title: add ? t(`让 ${names(people)} 当管理员？`, `Make ${names(people)} an operator?`) : t(`撤掉 ${names(people)} 的管理员？`, `Remove ${names(people)} as an operator?`),
    note: add
      ? t("他就能用命令改世界、踢人、封人，等级够的话还能关服。给信得过的人。", "They can change the world, kick and ban with commands, and with a high enough level stop the server. Only for people you trust.")
      : t("他还能进来玩，只是不能再用管理员的命令。", "They can still play, just not use operator commands."),
    confirm: add ? t("让他当", "Make operator") : t("撤掉", "Remove"),
    run: () => rank(people, add),
  });
