import { type ReactNode, useEffect, useState } from "react";
import styled from "styled-components";

import { useServer } from "../../state/ServerContext";
import { world } from "../../state/world";
import { textShadow } from "../../theme/mixins";
import { Button, TextInput } from "../ui";

/** 世界页右边几栏共用的排版。 / Layout shared by the panels of the world page. */
export const Stack = styled.div`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 16px;
  line-height: 1.5;
  overflow-wrap: anywhere;
  p { color: ${({ theme }) => theme.color.textDim}; }
  p[role="alert"] { color: ${({ theme }) => theme.color.red}; }
`;

export const Line = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
`;

const Section = styled.section`
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 8px;
  padding-top: 14px;
  border-top: 2px solid ${({ theme }) => theme.color.rule};
  &:first-child { padding-top: 0; border-top: 0; }
  & > header { display: flex; flex-wrap: wrap; align-items: baseline; gap: 0 12px; }
  h3 { font-size: 18px; ${textShadow()} }
  & > header > p { margin-left: auto; }
`;

export function Block({ title, aside, children }: { title: ReactNode; aside?: ReactNode; children: ReactNode }) {
  return <Section><header><h3>{title}</h3>{aside && <p>{aside}</p>}</header>{children}</Section>;
}

const Note = styled.div`
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px 12px;
  padding: 8px 12px;
  border: 2px solid ${({ theme }) => theme.color.goldDeep};
  background: ${({ theme }) => theme.color.well};
  color: ${({ theme }) => theme.color.text};
  & > span { flex: 1 1 200px; }
`;

/** 没开服时说一声改不了，旁边就能开。开着时什么都不画。 / Says why nothing can be changed, with a way out. */
export function Closed() {
  const { phase, settings, start } = useServer();
  const broken = world.use((view) => view.error !== null);
  if (phase === "running") return null;
  return (
    <Note role="status">
      <span>{phase === "stopping" ? "正在存盘停服，这会儿改不了。" : phase === "starting" ? "正在开服，开好就能改了。"
        : "没开服。这里是存档里的样子，开服后才能改。"}</span>
      {phase === "stopped" && !broken && settings && <Button type="button" $size="small" $variant="bamboo" onClick={() => void start()}>启动服务器</Button>}
    </Note>
  );
}

const Number_ = styled(TextInput)`
  width: 120px;
  height: 36px;
`;

/** 填整数的框：回车或者点到别处才算数，超出范围的收回到边上，填错了变回原来的。 */
export function NumberField({ value, min, max, label, disabled, onChange }: {
  value: number;
  min?: number | null;
  max?: number | null;
  label: string;
  disabled?: boolean;
  onChange: (value: number) => void;
}) {
  const [text, setText] = useState(String(value));
  useEffect(() => setText(String(value)), [value]);
  const number = /^\s*-?\d{1,10}\s*$/.test(text) ? Number(text) : null;
  const done = () => {
    if (number === null) return setText(String(value));
    const to = Math.min(max ?? Infinity, Math.max(min ?? -Infinity, number));
    setText(String(to));
    if (to !== value) onChange(to);
  };
  return (
    <Number_ inputMode="numeric" aria-label={label} aria-invalid={number === null} disabled={disabled} value={text}
      onChange={(event) => setText(event.target.value)} onBlur={done}
      onKeyDown={(event) => event.key === "Enter" && done()} />
  );
}
