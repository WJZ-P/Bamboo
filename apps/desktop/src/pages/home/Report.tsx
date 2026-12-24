import { useEffect, useState } from "react";
import styled from "styled-components";

import { readReport } from "../../api";
import { errorText, t } from "../../i18n";
import { Button, copyText, Dialog, Icon, Skeleton } from "../../ui";

/* 摊开的一张纸，原文照放。 */
const Paper = styled.pre`
  max-height: 50vh;
  padding: 12px 16px;
  overflow: auto;
  border: 2px solid #1d1206;
  background: #f3e6cf;
  color: #2a1c0c;
  font: 14px / 20px var(--mono);
  -webkit-font-smoothing: antialiased;
  text-shadow: none;
  user-select: text;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
`;

function Report({ name, onClose }: { name: string; onClose: () => void }) {
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<unknown>();
  useEffect(() => {
    let gone = false;
    readReport(name).then((value) => !gone && setText(value), (reason) => !gone && setError(reason));
    return () => {
      gone = true;
    };
  }, [name]);
  return (
    <Dialog
      width={860}
      title={t("崩溃报告", "Crash report")}
      icon={<Icon name="scroll" />}
      note={t(`crash-reports 文件夹里的 ${name}。反馈问题时把它整份发来最有用。`, `${name} in the crash-reports folder. Send all of it along when you report the problem.`)}
      onClose={onClose}
      error={error ? errorText(error) : undefined}
      actions={
        <>
          <Button onClick={onClose}>{t("关闭", "Close")}</Button>
          <Button icon="copy" disabled={!text} onClick={() => void copyText(text!, t("报告复制好了", "Report copied"))}>{t("复制全文", "Copy all")}</Button>
        </>
      }
    >
      {text === null ? !error && <Skeleton rows={8} /> : <Paper tabIndex={0} aria-label={name}>{text}</Paper>}
    </Dialog>
  );
}

export function ReportButton({ name }: { name: string }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button size="small" icon="scroll" onClick={() => setOpen(true)}>{t("看报告", "Read the report")}</Button>
      {open && <Report name={name} onClose={() => setOpen(false)} />}
    </>
  );
}
