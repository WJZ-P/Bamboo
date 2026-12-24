import { useEffect, useState } from "react";
import styled from "styled-components";

import { crashReports, readReport } from "../../api";
import { errorText, formatBytes, formatWhen, t } from "../../i18n";
import { onServerState } from "../../state/server";
import { createQuery } from "../../state/store";
import { Button, copyText, cut, Dialog, Dim, Empty, Icon, media, scroll, Skeleton, wellFace, Window } from "../../ui";
import { type Here, move } from "./address";

const reports = createQuery(crashReports);

const Item = styled.button`
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  min-height: 48px;
  padding: 4px 10px;
  border: 2px solid transparent;
  background: rgb(0 0 0 / 0.34);
  text-align: start;

  li + li > & { margin-top: 4px; }
  & > span { ${cut} flex: 1; }
  & > small { flex: none; color: var(--dim); font-size: inherit; }
  ${media.mouse} { &:hover { border-color: var(--edge); background: rgb(255 255 255 / 0.12); } }
  &:active { transform: translateY(2px); }
`;

const Paper = styled.div`
  max-height: min(60dvh, 620px);
  padding: 10px 12px;
  ${wellFace}
  background-color: #101218;
  color: #e6e8ee;
  text-shadow: none;
  ${scroll}
  overflow-x: hidden;

  & > pre {
    font-family: ui-monospace, Menlo, Consolas, monospace;
    font-size: 13px;
    line-height: 18px;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    content-visibility: auto;
    contain-intrinsic-size: auto 3600px;
  }
`;

/** 一兆字切成几十块，只画看得见的。 / Split so only what is on screen is laid out. */
function pieces(text: string) {
  const lines = text.split("\n");
  return Array.from({ length: Math.ceil(lines.length / 200) }, (_, index) => lines.slice(index * 200, (index + 1) * 200).join("\n"));
}

function Read({ name, onClose }: { name: string; onClose: () => void }) {
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [turn, setTurn] = useState(0);
  useEffect(() => {
    let left = false;
    setText(null);
    setError(null);
    readReport(name).then((value) => left || setText(value), (reason: unknown) => left || setError(reason));
    return () => { left = true; };
  }, [name, turn]);
  return (
    <Dialog
      title={t("报告", "Report")}
      note={t(`${name}。要请人帮忙看，把整份发给他`, `${name}. To get help, send the whole report`)}
      width={920}
      onClose={onClose}
      actions={<>
        <Button onClick={onClose}>{t("关上", "Close")}</Button>
        <Button tone="bamboo" icon="copy" disabled={text === null} onClick={() => void copyText(text ?? "", t("复制好了", "Copied"))}>{t("复制整份", "Copy it all")}</Button>
      </>}
    >
      {error !== null ? <Empty bad title={t("没读出来", "Could not read it")} note={errorText(error)}><Button onClick={() => setTurn(turn + 1)}>{t("再读一次", "Try again")}</Button></Empty>
        : text === null ? <Skeleton rows={5} rowHeight={40} />
        : <Paper tabIndex={0} role="document" aria-label={name}>{pieces(text).map((piece, index) => <pre key={index}>{piece}</pre>)}</Paper>}
    </Dialog>
  );
}

/** 崩溃报告。 */
export function Crashes({ here }: { here: Here }) {
  const { value, error, loading } = reports.useAnswer();
  useEffect(() => onServerState(() => reports.touch()), []);
  const [all, setAll] = useState(false);
  return (
    <Window title={t("崩溃报告", "Crash reports")}>
      {error && !value ? <Empty bad title={t("没读出来", "Could not read them")} note={errorText(error)}><Button busy={loading} onClick={() => void reports.refresh()}>{t("再读一次", "Try again")}</Button></Empty>
        : !value ? <Skeleton rows={2} rowHeight={52} />
        : !value.length ? <Dim>{t("一份都没有，没崩过", "None. It has never crashed")}</Dim>
        : (
          <ul>
            {(all ? value : value.slice(0, 5)).map((report) => (
              <li key={report.name}>
                <Item type="button" onClick={() => move(here, { report: report.name })}>
                  <Icon name="scroll" />
                  <span title={report.name}>{report.kind === "crash" ? t("服务器崩溃", "Server crash") : t("一个岛卡死", "An island hung")}</span>
                  <small>{formatWhen(report.atMs)}{t("，", ", ")}{formatBytes(report.bytes)}</small>
                </Item>
              </li>
            ))}
          </ul>
        )}
      {value && value.length > 5 && <Button size="small" style={{ marginTop: 10 }} onClick={() => setAll(!all)}>{all ? t("只看最近的", "Only recent ones") : t(`全部 ${value.length} 份`, `All ${value.length}`)}</Button>}
      {here.report !== null && <Read name={here.report} onClose={() => move(here, { report: null })} />}
    </Window>
  );
}
