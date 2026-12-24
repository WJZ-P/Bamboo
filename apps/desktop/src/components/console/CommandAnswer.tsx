import styled from "styled-components";

import { Glyph } from "../../art/Pix";
import { appear, focusRing, springy, wellSurface } from "../../theme/mixins";
import { answer } from "./answers";

const TONE = { busy: "textDim", ok: "green", bad: "red" } as const;

const Box = styled.section<{ $tone: (typeof TONE)[keyof typeof TONE] }>`
  ${wellSurface}
  position: relative;
  display: grid;
  grid-template-columns: auto minmax(0, 1fr);
  flex: none;
  gap: 0 8px;
  max-height: min(126px, 24dvh);
  margin-top: var(--gap);
  padding: 4px 44px 4px 12px;
  overflow-y: auto;
  border-left: 4px solid ${({ theme, $tone }) => theme.color[$tone]};
  overflow-wrap: anywhere;
  user-select: text;
  ${appear}

  & > svg { margin-top: 4px; color: ${({ theme, $tone }) => theme.color[$tone]}; }
  & > div > span { color: ${({ theme }) => theme.color.textDim}; }
  & > div > strong { font-weight: normal; color: ${({ theme, $tone }) => theme.color[$tone]}; }
  pre { margin: 0; font: inherit; white-space: pre-wrap; }
`;

const Hide = styled.button`
  position: absolute;
  top: 0;
  right: 4px;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 32px;
  height: 32px;
  padding: 0;
  border: 0;
  background: none;
  color: ${({ theme }) => theme.color.textDim};
  ${focusRing}
  ${springy}
  &:hover { color: ${({ theme }) => theme.color.edge}; }
`;

/** 命令栏上面的一小块：刚发的命令做成了没有，服务器怎么说。 / Whether the last command worked and what it said. */
export function CommandAnswer() {
  const last = answer.use((value) => value);
  if (!last) return null;
  const { line, state, output } = last;
  return (
    <Box key={line} $tone={TONE[state]} role="status" aria-label="刚发的命令和结果" tabIndex={0}>
      <Glyph name={state === "ok" ? "check" : state === "bad" ? "cross" : "chevronRight"} />
      <div>
        <span>{line}</span> <strong>· {state === "busy" ? "正在做…" : state === "ok" ? "做好了" : "没做成"}</strong>
        {output.length > 0 && <pre>{output.join("\n")}</pre>}
      </div>
      {state !== "busy" && <Hide type="button" aria-label="收起结果" title="收起结果" onClick={() => answer.set(null)}><Glyph name="cross" /></Hide>}
    </Box>
  );
}
