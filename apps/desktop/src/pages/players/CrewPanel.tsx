import { useMemo, useState } from "react";
import styled from "styled-components";

import { formatNumber, t } from "../../i18n";
import { players } from "../../state/players";
import { usePhase } from "../../state/server";
import { Button, Dim, Head, Icon, Line, Notice, Stack, tip, Window } from "../../ui";
import { quietly, teleport, whitelist } from "./act";
import { people as howMany } from "./cells";
import { crew, togglePick } from "./crew";
import type { Doing } from "./dialogs";
import { StartButton } from "./lists";
import { Modes, Whisper } from "./Person";

/** 一次最多画这么多张脸，再多写个数。 */
const FACES = 45;

const Faces = styled.ul`
  display: flex;
  flex-wrap: wrap;
  gap: 4px;

  & button {
    display: grid;
    place-items: center;
    width: 44px;
    height: 44px;
    background: #8b8b8b;
    box-shadow: inset 2px 2px 0 #373737, inset -2px -2px 0 #ffffff;
  }

  & button:hover,
  & button:focus-visible {
    background: #c98a80;
  }

  & li:last-child > span {
    display: grid;
    place-items: center;
    min-width: 44px;
    height: 44px;
  }
`;

/** 选上的几个人，和能一起对他们做的事。 */
export function CrewPanel({ onDo }: { onDo: (doing: Doing) => void }) {
  const picked = crew.use((view) => view.picked);
  const byUuid = players.use((view) => view.byUuid);
  const running = usePhase() === "running";
  const [step, setStep] = useState<number | null>(null);
  const people = useMemo(() => [...picked].map(([uuid, name]) => ({ uuid, name })), [picked]);
  const here = people.filter(({ uuid }) => byUuid.has(uuid));
  const away = people.length - here.length;
  if (!people.length) {
    return (
      <Window look="chest" title={t("选几个人", "Pick several")}>
        <p>{t("在名单里点他们，或者按「全选上」。选好以后在这里一起踢、封、传送。", "Press players in the list, or Pick all. Then kick, ban or teleport them together here.")}</p>
      </Window>
    );
  }
  const modes = new Set(here.map(({ uuid }) => byUuid.get(uuid)?.mode));
  const same = modes.size === 1 ? ([...modes][0] ?? null) : null;
  return (
    <Window look="chest" title={t(`选了 ${formatNumber(people.length)} 个人`, `${howMany(people.length)} picked`)}>
      <Stack>
        <Faces aria-label={t("选上的人", "Players picked")}>
          {people.slice(0, FACES).map((person) => (
            <li key={person.uuid}>
              <button
                type="button"
                aria-label={t(`${person.name}，点一下不选他`, `${person.name}, press to leave out`)}
                {...tip({ title: person.name, lore: byUuid.has(person.uuid) ? undefined : t("不在线", "Offline"), note: t("点一下不选他", "Press to leave out") })}
                onClick={() => togglePick(person)}
              >
                <Head id={person.uuid} size={32} away={!byUuid.has(person.uuid)} />
              </button>
            </li>
          ))}
          {people.length > FACES && <li><span>{t(`还有 ${people.length - FACES} 个`, `+${people.length - FACES}`)}</span></li>}
        </Faces>
        {!running ? (
          <Notice tone="wait" icon="night" action={<StartButton />}>{t("没开服，现在什么都做不了。", "The server is stopped, so nothing can be done to them now.")}</Notice>
        ) : (
          <>
            {away > 0 && (
              <Dim>
                {here.length
                  ? t(`有 ${away} 个不在线：踢、传送、换模式、说话只对在线的 ${here.length} 个。`, `${howMany(away)} offline: kicks, teleports, modes and messages only reach the ${here.length} online.`)
                  : t("都不在线，只能封、改白名单。", "None of them are online, so only bans and the whitelist work.")}
              </Dim>
            )}
            {here.length > 0 && (
              <>
                <Whisper people={here} label={t(`对这 ${here.length} 个人说`, `Tell these ${howMany(here.length)}`)} />
                <Modes people={here} now={same} label={<Dim>{t("一起换模式", "Switch them all")}</Dim>} />
              </>
            )}
            <Line $gap={8}>
              {here.length > 0 && (
                <>
                  <Button size="small" onClick={() => onDo({ kind: "teleport", people: here })}>{t("传送到…", "Teleport…")}</Button>
                  <Button size="small" onClick={() => void quietly(teleport(here, "spawn", t("在出生点", "At spawn")))}>{t("回出生点", "To spawn")}</Button>
                </>
              )}
              <Button
                size="small"
                busy={step === null ? undefined : step / people.length}
                onClick={async () => {
                  setStep(0);
                  await whitelist(people, true, setStep);
                  setStep(null);
                }}
              >
                <Icon name="shield" dots={0.5} />{t("加进白名单", "Whitelist")}
              </Button>
            </Line>
            <Line $gap={8}>
              {here.length > 0 && <Button size="small" tone="redstone" onClick={() => onDo({ kind: "kick", people: here })}>{t(`踢 ${here.length} 个人…`, `Kick ${here.length}…`)}</Button>}
              <Button size="small" tone="redstone" onClick={() => onDo({ kind: "ban", people })}>{t(`封 ${people.length} 个人…`, `Ban ${people.length}…`)}</Button>
            </Line>
          </>
        )}
      </Stack>
    </Window>
  );
}
