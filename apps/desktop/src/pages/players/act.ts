import { type BanDetail, type PlayerAction, playerAction } from "../../api";
import { errorText, formatPeople, t } from "../../i18n";
import { changeRoster, rosters } from "../../state/lists";
import { players } from "../../state/players";
import { createStore } from "../../state/store";
import { toast, type ToastAction } from "../../ui";
import { modeName } from "./words";

/** 对人做的事，和做完以后怎么说。每件都可能只做成一部分：谁没成、为什么，都要留得下来。 */
export interface Person {
  uuid: string;
  name: string;
}

export interface Failure {
  who: Person;
  why: string;
}

export interface Outcome {
  done: Person[];
  failed: Failure[];
}

/** 一批没做全的，写在页面上，直到有人看过。 / What did not work out stays on the page until read. */
export interface Report extends Outcome {
  /** 「踢出去」：拼在「没有……」后面。 */
  what: string;
  /** 再对没成的几个做一次。 */
  again: (people: Person[]) => Promise<Outcome>;
}
export const report = createStore<Report | null>(null);

const why = (reason: "offline" | "protected" | "noPlace") =>
  ({
    offline: t("他不在线了", "No longer online"),
    protected: t("有个插件不让这么做", "A plugin does not allow it"),
    noPlace: t("要去的地方没有了：那个人刚下线", "Nowhere to go: that player has just left"),
  })[reason];

const online = ({ uuid }: Person) => players.get().byUuid.has(uuid);

/** 对在线的人做。整批都没送到（没开服、世界没反应）会抛出原因。 */
export async function act(people: readonly Person[], action: PlayerAction): Promise<Outcome> {
  const { done, failed } = await playerAction(people.map(({ uuid }) => uuid), action);
  const made = new Set(done);
  const reasons = new Map(failed.map((each) => [each.uuid, each.why]));
  return {
    done: people.filter(({ uuid }) => made.has(uuid)),
    // 哪边都没提到的也算没成，不能当没这个人。 / Someone in neither list did not happen either.
    failed: people.filter(({ uuid }) => !made.has(uuid)).map((who) => ({ who, why: why(reasons.get(who.uuid) ?? "offline") })),
  };
}

type Listed = "operators" | "whitelist" | "bans";
type More = { reason?: string; untilMs?: number };

const removeFrom = (list: Listed, id: string) => changeRoster({ list, add: false, id });

/**
 * 加进一份名单。按 UUID 认人最准，可是很久没来的人后端只认得名字；这时按名字再加一次，再看加进去的是不是同一个
 * 人：正版玩家改过名的话，旧名字可能已经是别人的了。
 *
 * Adds by UUID, or by name for people the backend has forgotten, then checks it was the same person: an old
 * name may belong to someone else by now.
 */
async function addTo(list: Listed, { uuid, name }: Person, more: More = {}) {
  if (!uuid) return changeRoster({ list, add: true, name, ...more });
  try {
    await changeRoster({ list, add: true, id: uuid, ...more });
  } catch (error) {
    if (!name) throw error;
    const before = new Set(rosters.get().value?.[list].map(({ id }) => id));
    await changeRoster({ list, add: true, name, ...more });
    const now: readonly { id: string }[] = rosters.get().value?.[list] ?? [];
    if (now.some(({ id }) => id === uuid)) return;
    for (const { id } of now.filter((each) => !before.has(each.id))) await removeFrom(list, id);
    throw new Error(t(`「${name}」这个名字现在是别人的了`, `The name "${name}" belongs to someone else now`));
  }
}

/** 一个一个改名单：后端一次只改一条。`step` 报做到第几个。 */
async function each(people: readonly Person[], change: (person: Person) => Promise<unknown>, step?: (done: number) => void) {
  const outcome: Outcome = { done: [], failed: [] };
  for (const [index, who] of people.entries()) {
    step?.(index);
    try {
      await change(who);
      outcome.done.push(who);
    } catch (error) {
      outcome.failed.push({ who, why: errorText(error) });
    }
  }
  return outcome;
}

export interface BanTerms {
  reason: string;
  untilMs: number | null;
  withIp: boolean;
}

/** 封禁。在线的顺便踢出去，能连 IP；不在线的只封得了账号。 / Offline players have no address to ban. */
export async function ban(people: readonly Person[], { reason, untilMs, withIp }: BanTerms, step?: (done: number) => void): Promise<Outcome> {
  const here = people.filter(online);
  const first = here.length ? await act(here, { kind: "ban", reason, untilMs, withIp }) : { done: [], failed: [] };
  // 点下去的那一刻刚走的，照不在线的封。 / Anyone who left just then is banned as an offline player.
  const gone = first.failed.filter(({ who }) => !online(who)).map(({ who }) => who);
  const away = [...people.filter((person) => !here.includes(person)), ...gone];
  const terms = { reason: reason || undefined, untilMs: untilMs ?? undefined };
  const second = await each(away, (person) => addTo("bans", person, terms), step);
  return {
    done: [...first.done, ...second.done],
    failed: [...first.failed.filter(({ who }) => !gone.includes(who)), ...second.failed],
  };
}

/** 一件事怎么说：做成了、没做成。`names` 是「Steve」或者「Steve 等 5 人」。 */
interface Said {
  what: string;
  title: (names: string) => string;
  text?: string;
  icon?: "head" | "sign" | "map" | "barrier" | "shield" | "crown" | "sword";
  undo?: ToastAction;
}

export const names = (people: readonly Person[]) => formatPeople(people.map(({ name }) => name));

/**
 * 做完说一声。都成了就一条通知；只有一个人、没成，说他为什么；几个人里有没成的，留在页面上一个个写出来。
 *
 * One toast when all went well, the reason when it was about one person, and a list on the page otherwise.
 */
export function tell({ done, failed }: Outcome, said: Said, again: Report["again"]) {
  if (done.length) toast({ title: said.title(names(done)), text: said.text, icon: said.icon ?? "head" }, failed.length ? undefined : said.undo);
  if (!failed.length) report.set(null);
  else if (failed.length === 1 && !done.length) {
    toast.bad({ title: t(`没能把 ${failed[0].who.name} ${said.what}`, `${failed[0].who.name}: could not ${said.what}`), text: failed[0].why });
  } else report.set({ what: said.what, done, failed, again });
}

export async function kick(people: Person[], reason: string): Promise<Outcome> {
  const outcome = await act(people, { kind: "kick", reason });
  tell(
    outcome,
    { what: t("踢出去", "kick"), title: (who) => t(`${who} 被踢出去了`, `${who} kicked`), text: t("还能再进来", "They can come back") },
    (left) => kick(left, reason),
  );
  return outcome;
}

export async function banAll(people: Person[], terms: BanTerms, step?: (done: number) => void): Promise<Outcome> {
  const outcome = await ban(people, terms, step);
  tell(
    outcome,
    {
      what: t("封掉", "ban"), title: (who) => t(`${who} 被封了`, `${who} banned`), icon: "barrier",
      text: t("在「封禁」里能放出来", "Undo it under Banned"),
    },
    (left) => banAll(left, terms),
  );
  return outcome;
}

export async function teleport(people: Person[], to: Extract<PlayerAction, { kind: "teleport" }>["to"], where: string): Promise<Outcome> {
  const outcome = await act(people, { kind: "teleport", to });
  tell(
    outcome,
    { what: t("送过去", "teleport"), title: (who) => t(`${who} 传送好了`, `${who} teleported`), text: where, icon: "map" },
    (left) => teleport(left, to, where),
  );
  return outcome;
}

export async function setMode(people: Person[], to: Extract<PlayerAction, { kind: "mode" }>["to"]): Promise<Outcome> {
  const outcome = await act(people, { kind: "mode", to });
  tell(
    outcome,
    { what: t("换模式", "change the mode"), title: (who) => t(`${who} 换成了${modeName(to)}`, `${who}: now in ${modeName(to)}`), icon: "sword" },
    (left) => setMode(left, to),
  );
  return outcome;
}

export async function whisper(people: Person[], text: string): Promise<Outcome> {
  const outcome = await act(people, { kind: "message", text });
  tell(
    outcome,
    { what: t("私信到", "message"), title: (who) => t(`说给 ${who} 了`, `Told ${who}`), text, icon: "sign" },
    (left) => whisper(left, text),
  );
  return outcome;
}

/** 加进或者移出白名单。移错了能撤销。 */
export async function whitelist(people: Person[], add: boolean, step?: (done: number) => void): Promise<Outcome> {
  const outcome = await each(people, (person) => (add ? addTo("whitelist", person) : removeFrom("whitelist", person.uuid)), step);
  tell(
    outcome,
    {
      what: add ? t("加进白名单", "add to the whitelist") : t("移出白名单", "take off the whitelist"),
      title: (who) => (add ? t(`${who} 加进白名单了`, `${who} whitelisted`) : t(`${who} 移出白名单了`, `${who} taken off the whitelist`)),
      icon: "shield",
      undo: add ? undefined : { label: t("撤销", "Undo"), run: () => void whitelist(outcome.done, true) },
    },
    (left) => whitelist(left, add),
  );
  return outcome;
}

/** 给管理员，或者撤掉。 */
export async function rank(people: Person[], add: boolean): Promise<Outcome> {
  const outcome = await each(people, (person) => (add ? addTo("operators", person) : removeFrom("operators", person.uuid)));
  tell(
    outcome,
    {
      what: add ? t("设成管理员", "make an operator") : t("撤掉管理员", "remove as an operator"),
      title: (who) => (add ? t(`${who} 是管理员了`, `${who}: now an operator`) : t(`${who} 不再是管理员`, `${who}: no longer an operator`)),
      icon: "crown",
    },
    (left) => rank(left, add),
  );
  return outcome;
}

/** 放出来。放错了能照原来的期限和理由再封上。 */
export async function pardon(people: (Person & { ban?: BanDetail })[]): Promise<Outcome> {
  const outcome = await each(people, ({ uuid }) => removeFrom("bans", uuid));
  const [one] = people;
  tell(
    outcome,
    {
      what: t("放出来", "unban"), title: (who) => t(`${who} 放出来了`, `${who} unbanned`), text: t("现在能进来了", "They can join again"),
      undo: people.length === 1 && one.ban
        ? {
            label: t("撤销", "Undo"),
            run: () => void quietly(banAll([one], { reason: one.ban?.reason ?? "", untilMs: one.ban?.expiresAtMs ?? null, withIp: false })),
          }
        : undefined,
    },
    pardon,
  );
  return outcome;
}

/** 放开一个地址。单独加地址后端不做：封人的时候可以连他的 IP 一起封。 */
export async function pardonAddress(ip: string) {
  await changeRoster({ list: "ipBans", add: false, ip });
  toast({ title: t(`${ip} 放开了`, `${ip} unbanned`), text: t("从这个地址来的人又能进来了", "People at this address can join again"), icon: "barrier" });
}

/** 放着不等的那种：整批没送到时弹一条。 / For fire-and-forget buttons. */
export const quietly = (work: Promise<unknown>) => work.then(() => true, (error) => (toast.bad(error), false));
