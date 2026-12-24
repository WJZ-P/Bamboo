import { useState } from "react";
import styled from "styled-components";

import { n, t } from "../../i18n";
import { Button, Head, Icon, Line, windowFace } from "../../ui";
import { type Failure, quietly, report } from "./act";

const Box = styled.section`
  display: grid;
  flex: none;
  gap: 10px;
  margin-bottom: 14px;
  padding: 10px 14px 14px;
  ${windowFace}
  background-color: rgb(74 18 14 / 0.96);

  & > header {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  & > ul {
    display: grid;
    gap: 6px;
    max-height: 196px;
    overflow-y: auto;
  }

  & li {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  & li > div {
    min-width: 0;
    overflow-wrap: anywhere;
  }

  & li span {
    color: var(--dim);
  }
`;

/** 一批里没做成的几个：谁、为什么，能只对他们再来一次。看过了才收起来。 */
export function ReportNote() {
  const said = report.use((value) => value);
  const [busy, setBusy] = useState(false);
  if (!said) return null;
  const { what, done, failed, again } = said;
  const retry = async () => {
    setBusy(true);
    await quietly(again(failed.map(({ who }: Failure) => who)));
    setBusy(false);
  };
  return (
    <Box role="alert">
      <header>
        <Icon name="warning" />
        <h3>
          {done.length
            ? t(`${done.length} 个人成了，${failed.length} 个人没能${what}`, `${done.length} done. Could not ${what} ${n(failed.length, "player")}`)
            : t(`${failed.length} 个人都没能${what}`, `Could not ${what} any of the ${n(failed.length, "player")}`)}
        </h3>
      </header>
      <ul tabIndex={0} aria-label={t("没成的人", "Who it failed for")}>
        {failed.map(({ who, why }) => (
          <li key={who.uuid || who.name}>
            {who.uuid ? <Head id={who.uuid} size={24} /> : <Icon name="head" />}
            <div>{who.name} <span>{why}</span></div>
          </li>
        ))}
      </ul>
      <Line $end>
        <Button size="small" busy={busy} onClick={retry}>{t("对他们再试一次", "Try them again")}</Button>
        <Button size="small" onClick={() => report.set(null)}>{t("知道了", "OK")}</Button>
      </Line>
    </Box>
  );
}
